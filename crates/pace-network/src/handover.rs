//! Handing the fleet's root key to a viewing device already in the fleet:
//! one an admin device makes an admin
//! device later (Make Admin in the apps, `pace admin add`).
//!
//! Neither side has a secret to prove here, and neither needs one: both
//! keys are in the roster. The admin device names the member's viewing
//! key it offers the key to (read from the roster), signs a roster that says where it is offering
//! (`Member::key_offer`), passes it to the fleet's computers, and listens.
//! The member, the next time it takes the roster, finds the offer and
//! calls. Then:
//!
//! - the admin device hands the key only to a caller whose TLS key is the
//!   very viewing key it offered to ([`may_offer`]): the handshake proves
//!   the caller holds it;
//! - the caller takes the key only from a device whose TLS key the roster
//!   it holds, signed by the root key, names as an admin device's viewing
//!   key ([`may_take_from`]), and keeps it only if it is that fleet's root
//!   key and the roster that came with it makes the caller an admin device
//!   ([`crate::join::accept_root_key`]).
//!
//! The address in the offer is a hint and nothing more: whatever answers
//! there must prove a key the roster names. A key the roster holds only
//! as a computer's host key is never offered the key.

use crate::{
    Fingerprint, NetError,
    exchange::{finish, fleet_err, recv, refuse},
    fleet::{Fleet, FleetDir, RootKey, Roster},
    send_control,
};
use pace_protocol::{
    VERSION,
    control::{Control, Purpose},
};
use quinn::Connection;
use std::time::Duration;

/// How long an offer stands, by default.
pub const LIFETIME: Duration = Duration::from_secs(10 * 60);

/// How long a caller is given, from its hello to its last word.
const CALLER_TIME: Duration = Duration::from_secs(15);

/// Whether the admin device may hand the root key to `peer`, the TLS key
/// of a caller, for an offer made to the viewing key `offered`: the two
/// must be the same key, and the roster must list it as a member's
/// viewing key, and not removed.
pub fn may_offer(roster: &Roster, offered: &Fingerprint, peer: &Fingerprint) -> Result<(), String> {
    if peer != offered {
        return Err("the fleet key is offered to another device".into());
    }
    if roster.is_removed(peer) {
        return Err("this device was removed from the fleet".into());
    }
    if !roster.admits_viewer(peer) {
        return Err("this key isn't a viewing device of the fleet".into());
    }
    Ok(())
}

/// Whether a device may take the root key from `peer`: the roster it holds
/// names `peer` as the viewing key of an admin device.
pub fn may_take_from(roster: &Roster, peer: &Fingerprint) -> Result<(), String> {
    let admin = roster
        .members
        .iter()
        .any(|m| m.admin && m.viewer == Some(*peer));
    if admin && !roster.is_removed(peer) {
        Ok(())
    } else {
        Err(format!(
            "the device that answered ({peer}) is not an admin device in this fleet's roster"
        ))
    }
}

/// The roster an offer to `name` is signed with: `at` where the admin
/// device listens.
pub fn offering(roster: &mut Roster, name: &str, at: Option<std::net::SocketAddr>) {
    if let Some(m) = roster
        .members
        .iter_mut()
        .find(|m| m.name.eq_ignore_ascii_case(name))
    {
        m.key_offer = at;
    }
}

/// What came of an offer's one caller.
#[derive(Debug)]
pub enum Offered {
    /// The member holds the key now, and the roster says it is an admin
    /// device.
    Taken(Box<Fleet>),
    /// The roster says so, but the key may not have reached it: why.
    Unfinished(Box<Fleet>, String),
    /// Turned away; the reason, as the caller was told it.
    Refused(String),
}

/// The admin device's side, for one caller of an offer to the viewing key
/// `offered`. `root` is the fleet's root key; nothing is signed or sent
/// with it unless the caller is that key. `own` is this device's viewing
/// key, which says who signed the roster that follows.
pub async fn offer(
    conn: &Connection,
    dir: &FleetDir,
    root: &RootKey,
    own: Fingerprint,
    offered: Fingerprint,
    peer: Fingerprint,
) -> Result<Offered, NetError> {
    let (mut send, mut recv_stream) =
        match tokio::time::timeout(CALLER_TIME, conn.accept_bi()).await {
            Ok(streams) => streams?,
            Err(_) => return Ok(Offered::Refused("the caller said nothing".into())),
        };
    let hello = tokio::time::timeout(CALLER_TIME, recv(&mut recv_stream)).await;
    match hello {
        Ok(Ok(Control::FleetHello {
            version,
            purpose: Purpose::HandOver,
            ..
        })) if version == VERSION => {}
        Ok(Ok(Control::FleetHello { version, .. })) if version != VERSION => {
            let reason =
                format!("this device speaks protocol version {VERSION}, the caller {version}");
            refuse(&mut send, &reason).await;
            return Ok(Offered::Refused(reason));
        }
        Ok(Ok(_)) => {
            let reason = "this device is offering the fleet key, and nothing else";
            refuse(&mut send, reason).await;
            return Ok(Offered::Refused(reason.into()));
        }
        Ok(Err(e)) => return Err(e),
        Err(_) => return Ok(Offered::Refused("the caller said nothing".into())),
    }
    let fleet = dir
        .load()
        .map_err(fleet_err)?
        .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?;
    if let Err(reason) = may_offer(&fleet.roster, &offered, &peer) {
        refuse(&mut send, &reason).await;
        return Ok(Offered::Refused(reason));
    }
    // Now the roster says so, and the offer is over: the same order as
    // joining, so a device the key did not reach is named an admin
    // device that holds no key (and says so), never the other way round.
    let mut roster = fleet.roster.clone();
    let Some(member) = roster.members.iter_mut().find(|m| m.viewer == Some(peer)) else {
        let reason = "this key isn't a viewing device of the fleet";
        refuse(&mut send, reason).await;
        return Ok(Offered::Refused(reason.into()));
    };
    member.admin = true;
    member.key_offer = None;
    let name = member.name.clone();
    roster.advance(&fleet.roster, &own);
    let signed = root.sign(&roster).map_err(fleet_err)?;
    let fleet = dir.adopt(&signed).map_err(fleet_err)?;
    let closing = async {
        send_control(&mut send, &Control::Roster { signed }).await?;
        send_control(
            &mut send,
            &Control::RootKey {
                pkcs8: root.pkcs8().to_vec(),
            },
        )
        .await?;
        finish(&mut send).await;
        recv(&mut recv_stream).await
    };
    let unfinished = match tokio::time::timeout(CALLER_TIME, closing).await {
        Ok(Ok(Control::FleetDone { .. })) => None,
        Ok(Ok(Control::Bye { reason })) => Some(format!("{name} refused it: {reason}")),
        Ok(Ok(other)) => Some(format!("{name} answered {other:?}")),
        Ok(Err(e)) => Some(format!("the connection failed: {e}")),
        Err(_) => Some(format!("{name} stopped answering")),
    };
    Ok(match unfinished {
        None => Offered::Taken(Box::new(fleet)),
        Some(why) => Offered::Unfinished(Box::new(fleet), why),
    })
}

/// The member's side: takes the root key from `peer`, which must be an
/// admin device in the roster held here. Returns the key, checked, for the
/// caller to keep; the roster that came with it is kept already.
pub async fn take(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
) -> Result<RootKey, NetError> {
    let fleet = dir
        .load()
        .map_err(fleet_err)?
        .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?;
    may_take_from(&fleet.roster, &peer).map_err(NetError::Fleet)?;
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::HandOver,
            fleet: None,
            invite: None,
        },
    )
    .await?;
    let signed = match recv(&mut recv_stream).await? {
        Control::Roster { signed } => signed,
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "expected the fleet's list, got {other:?}"
            )));
        }
    };
    // Signed by this fleet's root key and newer, or the one held already.
    let fleet = match fleet.check_newer(&signed) {
        Ok(_) => dir.adopt(&signed).map_err(fleet_err)?,
        Err(crate::fleet::FleetError::NotNewer { .. }) => dir
            .load()
            .map_err(fleet_err)?
            .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?,
        Err(e) => {
            let reason = format!("the fleet's list was refused: {e}");
            refuse(&mut send, &reason).await;
            return Err(NetError::Fleet(reason));
        }
    };
    let pkcs8 = match recv(&mut recv_stream).await? {
        Control::RootKey { pkcs8 } => pkcs8,
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        other => {
            return Err(NetError::Control(format!(
                "expected the fleet key, got {other:?}"
            )));
        }
    };
    let key = match crate::join::accept_root_key(&fleet.root, &fleet.roster, &own, &pkcs8) {
        Ok(key) => key,
        Err(reason) => {
            refuse(&mut send, &format!("didn't take the fleet key: {reason}")).await;
            return Err(NetError::Fleet(format!(
                "didn't take the fleet key: {reason}"
            )));
        }
    };
    send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: fleet.roster.version,
            fleet: Some(fleet.id()),
        },
    )
    .await?;
    finish(&mut send).await;
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fleet::Role;

    fn fp(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    fn roster() -> Roster {
        let mut roster = Roster::new();
        roster
            .enroll("laptop", Role::Viewer, fp(1), None, 0)
            .unwrap();
        roster.members[0].admin = true;
        roster
            .enroll("phone", Role::Viewer, fp(2), None, 0)
            .unwrap();
        roster.enroll("desk", Role::Host, fp(3), None, 0).unwrap();
        roster.enroll("old", Role::Viewer, fp(5), None, 0).unwrap();
        roster.removed.push(fp(5));
        roster
    }

    #[test]
    fn the_key_is_offered_only_to_the_viewing_key_named() {
        let roster = roster();
        may_offer(&roster, &fp(2), &fp(2)).unwrap();
        // Another caller, even one in the fleet, is not the offer's.
        assert!(may_offer(&roster, &fp(2), &fp(1)).is_err());
        assert!(may_offer(&roster, &fp(2), &fp(9)).is_err());
        // A computer's host key, a removed key and a stranger are never
        // offered it, even when named.
        assert!(may_offer(&roster, &fp(3), &fp(3)).is_err());
        assert!(may_offer(&roster, &fp(5), &fp(5)).is_err());
        assert!(may_offer(&roster, &fp(9), &fp(9)).is_err());
    }

    #[test]
    fn the_key_is_taken_only_from_an_admin_devices_viewing_key() {
        let mut roster = roster();
        may_take_from(&roster, &fp(1)).unwrap();
        // A viewing device that is not an admin device, a host and a
        // stranger hand over nothing.
        for other in [fp(2), fp(3), fp(9)] {
            assert!(may_take_from(&roster, &other).is_err(), "{other}");
        }
        // Nor does an admin device whose key was removed.
        roster.removed.push(fp(1));
        assert!(may_take_from(&roster, &fp(1)).is_err());
    }
}
