//! A host's key changing hands with the fleet's say.
//!
//! When a system service takes a computer's host key over, a copy of that
//! key taken before (by a program running as its owner) would go on being
//! this computer to the fleet. So the service makes a new key, and goes on
//! answering with the old one until an admin device signs the new one into
//! the roster, which removes the old one for good.
//!
//! Two statements carry a key that no roster names yet:
//!
//! - **A key change** ([`change`]): the new key, signing the old key's
//!   fingerprint. The host shows it in the fleet exchange, on a connection
//!   that proved the old key, and an admin device acts on it only when its
//!   person asks (`pace rekey`).
//! - **A vouch** ([`vouch`]): a service's key, saying for a few minutes
//!   that a viewing key may pair this computer in. A service's owner runs
//!   the pairing with the key they hold, and an administrator's approval is
//!   what produces the vouch.

use crate::{
    Fingerprint,
    identity::{DevicePublic, Identity, IdentityError},
};
use pace_protocol::control::{HostVouch, ViewerKey};
use std::sync::Mutex;

const CHANGE_CONTEXT: &[u8] = b"paceremote host key change v1\0";
const VOUCH_CONTEXT: &[u8] = b"paceremote host vouch v1\0";

/// How long a vouch is made for.
pub const VOUCH_FOR: u64 = 10 * 60;

/// The longest a vouch is believed for, whatever it says: one that runs
/// for days is not an approval of this pairing.
const VOUCH_AT_MOST: u64 = 60 * 60;

/// The new key each host last showed this program, by the key it proved:
/// what a device's apps offer to sign in. Kept for as long as the program
/// runs; every exchange with that host says it again or takes it back.
static WAITING: Mutex<Vec<(Fingerprint, Fingerprint)>> = Mutex::new(Vec::new());

/// What an exchange with the host that proved `host` said of a new key.
pub(crate) fn heard(host: Fingerprint, new: Option<Fingerprint>) {
    let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    waiting.retain(|(old, _)| *old != host);
    waiting.extend(new.map(|new| (host, new)));
}

/// The new key the host with the key `host` last showed, proved by that
/// key's connection and by the new key's own signature.
pub fn waiting(host: &Fingerprint) -> Option<Fingerprint> {
    let waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    waiting
        .iter()
        .find(|(old, _)| old == host)
        .map(|(_, new)| *new)
}

/// `next`'s statement that it replaces the key `old`.
pub fn change(old: &Fingerprint, next: &Identity) -> Result<ViewerKey, IdentityError> {
    Ok(ViewerKey {
        key: next.public_key_info().to_vec(),
        proof: next.sign(CHANGE_CONTEXT, old.as_bytes())?,
    })
}

/// The new key a host that proved `old` on this connection names, if its
/// proof is that key's own signature over `old`.
pub fn check_change(change: &ViewerKey, old: &Fingerprint) -> Option<Fingerprint> {
    let key = DevicePublic::from_spki(change.key.clone())?;
    let new = key.fingerprint();
    (new != *old && key.verify(CHANGE_CONTEXT, old.as_bytes(), &change.proof)).then_some(new)
}

fn vouch_body(viewer: &Fingerprint, until: u64) -> Vec<u8> {
    let mut body = viewer.as_bytes().to_vec();
    body.extend_from_slice(&until.to_be_bytes());
    body
}

/// `host`'s statement that `viewer` may pair this computer in, until
/// `until` (seconds since 1970).
pub fn vouch(
    host: &Identity,
    viewer: &Fingerprint,
    until: u64,
) -> Result<HostVouch, IdentityError> {
    Ok(HostVouch {
        key: host.public_key_info().to_vec(),
        until,
        proof: host.sign(VOUCH_CONTEXT, &vouch_body(viewer, until))?,
    })
}

/// The host key a vouch names, whoever says so: for the machine holding it.
pub fn vouched_key(vouch: &HostVouch) -> Option<Fingerprint> {
    Some(DevicePublic::from_spki(vouch.key.clone())?.fingerprint())
}

/// The host key that vouched for `viewer`, if the vouch is that key's own
/// signature, names this viewer, and stands at `now`.
pub fn check_vouch(vouch: &HostVouch, viewer: &Fingerprint, now: u64) -> Option<Fingerprint> {
    if vouch.until <= now || vouch.until > now.saturating_add(VOUCH_AT_MOST) {
        return None;
    }
    let key = DevicePublic::from_spki(vouch.key.clone())?;
    let host = key.fingerprint();
    (host != *viewer
        && key.verify(
            VOUCH_CONTEXT,
            &vouch_body(viewer, vouch.until),
            &vouch.proof,
        ))
    .then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key change counts only as the new key's own word about the very
    /// key it replaces: a stolen old key cannot name a key it does not
    /// hold, and a statement about one host says nothing of another.
    #[test]
    fn a_key_change_is_the_new_keys_own_word_about_the_old() {
        let (old, new, other) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let said = change(&old.fingerprint(), &new).unwrap();
        assert_eq!(
            check_change(&said, &old.fingerprint()),
            Some(new.fingerprint())
        );
        assert_eq!(check_change(&said, &other.fingerprint()), None);
        // Naming a key it never signed with.
        let forged = ViewerKey {
            key: other.public_key_info().to_vec(),
            ..said.clone()
        };
        assert_eq!(check_change(&forged, &old.fingerprint()), None);
        // A key does not replace itself.
        let same = change(&old.fingerprint(), &old).unwrap();
        assert_eq!(check_change(&same, &old.fingerprint()), None);
        // A statement of another kind by the same key is not one.
        let vouched = vouch(&new, &old.fingerprint(), 1000).unwrap();
        let crossed = ViewerKey {
            key: vouched.key,
            proof: vouched.proof,
        };
        assert_eq!(check_change(&crossed, &old.fingerprint()), None);
    }

    /// A vouch admits one viewing key, for a short time, on the host key's
    /// own signature.
    #[test]
    fn a_vouch_is_for_one_viewer_and_a_short_time() {
        let (host, viewer, other) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let now = 1_000_000;
        let given = vouch(&host, &viewer.fingerprint(), now + VOUCH_FOR).unwrap();
        assert_eq!(vouched_key(&given), Some(host.fingerprint()));
        assert_eq!(
            check_vouch(&given, &viewer.fingerprint(), now),
            Some(host.fingerprint())
        );
        assert_eq!(check_vouch(&given, &other.fingerprint(), now), None);
        // Run out, and to the second.
        assert_eq!(
            check_vouch(&given, &viewer.fingerprint(), now + VOUCH_FOR),
            None
        );
        // Its time changed after it was signed.
        let stretched = HostVouch {
            until: given.until + 1,
            ..given.clone()
        };
        assert_eq!(check_vouch(&stretched, &viewer.fingerprint(), now), None);
        // Signed for far too long.
        let long = vouch(&host, &viewer.fingerprint(), now + VOUCH_AT_MOST + 1).unwrap();
        assert_eq!(check_vouch(&long, &viewer.fingerprint(), now), None);
        // Another key's signature under this key's name.
        let forged = HostVouch {
            key: other.public_key_info().to_vec(),
            ..given.clone()
        };
        assert_eq!(check_vouch(&forged, &viewer.fingerprint(), now), None);
        // A key does not vouch for itself.
        let own = vouch(&viewer, &viewer.fingerprint(), now + VOUCH_FOR).unwrap();
        assert_eq!(check_vouch(&own, &viewer.fingerprint(), now), None);
    }
}
