//! Who has the screen open: every device the roster admits may view at
//! once, and what a device that asks to view gets. It joins whoever is
//! there. The same device coming back is a reconnect (its network
//! changed, or its viewer restarted) and takes its own place; one that
//! asked to (`Purpose::TakeOver`, sent after the person chose Disconnect
//! Others) ends every other session; and one that comes when as many
//! devices have the screen open as may is told so. Which keys may ask at
//! all is the fleet exchange's decision: a viewing device the host admits,
//! never another host's key (`pace_network::exchange`).

use pace_network::{Conn, Fingerprint, fleet::FleetDir};
use pace_protocol::control::MAX_VIEWERS;
use std::sync::Mutex;

/// Connections closed because their device connected again, by their
/// number, until their session has looked: each leaves as a device coming
/// straight back does, so a screen made for it waits for the new one
/// rather than going with the old.
static REPLACED: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Closes `conn`, replaced by a new connection from the same device.
pub fn replace(conn: &Conn) {
    REPLACED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(conn.stable_id());
    conn.close(
        2u32.into(),
        b"replaced by a new connection from the same device",
    );
}

/// Whether `conn` was closed for its device's new connection (`replace`).
/// Asked once, as its session ends.
pub fn was_replaced(conn: &Conn) -> bool {
    let mut list = REPLACED.lock().unwrap_or_else(|e| e.into_inner());
    let at = list.iter().position(|id| *id == conn.stable_id());
    at.map(|at| list.swap_remove(at)).is_some()
}

/// One viewing session in progress.
#[derive(Clone)]
pub struct Open {
    pub key: Fingerprint,
    pub conn: Conn,
    /// A guest's session: it counts among the devices a computer shows
    /// at once, and Disconnect Others, which ends the person's own other
    /// sessions, leaves it be (a guest is removed with its invite).
    pub guest: bool,
}

/// Why the device with key `peer` may no longer use this computer, whose
/// own key is `own`, or `None` while it may. A roster that cannot be read
/// admits nobody, as in the handshake: its writes replace the file whole,
/// so this is never a write of ours in flight.
pub fn not_admitted(fleet: &FleetDir, peer: &Fingerprint, own: &Fingerprint) -> Option<String> {
    refused(fleet, peer, own, |r| r.admits_viewer(peer))
}

/// Why the device with key `peer` may no longer look after this computer's
/// guests: [`not_admitted`], but that a host-only computer still looks
/// after its own.
pub fn not_looking_after(
    fleet: &FleetDir,
    peer: &Fingerprint,
    own: &Fingerprint,
) -> Option<String> {
    refused(fleet, peer, own, |r| r.looks_after(peer, own))
}

fn refused(
    fleet: &FleetDir,
    peer: &Fingerprint,
    own: &Fingerprint,
    may: impl Fn(&pace_network::fleet::Roster) -> bool,
) -> Option<String> {
    let f = match fleet.load() {
        Ok(Some(f)) => f,
        Ok(None) => return Some("this computer is no longer in a fleet".to_owned()),
        Err(e) => {
            tracing::warn!("cannot read the fleet roster, so admitting nobody: {e}");
            return Some(
                "this computer cannot read its fleet roster, so it admits nobody until it can"
                    .to_owned(),
            );
        }
    };
    if !may(&f.roster) {
        return Some(if f.roster.is_removed(peer) {
            "this device was removed from the fleet".to_owned()
        } else if f.roster.holds_back(peer) {
            pace_network::exchange::HOST_ONLY_REASON.to_owned()
        } else {
            "this device is no longer in the computer's fleet list".to_owned()
        });
    }
    pace_network::exchange::removed_here(&f, own)
}

/// What happens to a device that asks to view.
pub enum Admit {
    /// It views, beside whoever is there. `ending` are the sessions that
    /// end for it, by their connection's number: its own from before (a
    /// reconnect), and every other when it asked to disconnect them.
    Join { ending: Vec<(usize, Open)> },
    /// As many devices have the screen open as may, and none of them is
    /// this one: it is told who (`CLOSE_FULL`).
    Full,
}

/// The decision for `peer` while `open` have the screen open.
pub fn admit(open: &[Open], peer: Fingerprint, disconnect_others: bool) -> Admit {
    decide(
        open.iter().map(|o| (o.key, o.guest)),
        peer,
        disconnect_others,
    )
    .map_or(Admit::Full, |ending| Admit::Join {
        ending: ending
            .into_iter()
            .map(|i| (open[i].conn.stable_id(), open[i].clone()))
            .collect(),
    })
}

/// Which of the sessions open (by their place in `open`) end for `peer`
/// to view, or `None` when it cannot: the screen is full.
fn decide(
    open: impl Iterator<Item = (Fingerprint, bool)>,
    peer: Fingerprint,
    disconnect_others: bool,
) -> Option<Vec<usize>> {
    let mut ending = Vec::new();
    let mut staying = 0;
    for (i, (key, guest)) in open.enumerate() {
        if key == peer || (disconnect_others && !guest) {
            ending.push(i);
        } else {
            staying += 1;
        }
    }
    (staying < MAX_VIEWERS).then_some(ending)
}

/// The roster's name for `key`, for the close reason and the list of
/// viewers; empty when no roster lists it.
pub fn name_of(fleet: &FleetDir, key: &Fingerprint) -> String {
    fleet
        .load()
        .ok()
        .flatten()
        .and_then(|f| f.roster.member_with(key).map(|m| m.name.clone()))
        .unwrap_or_default()
}

/// The name this computer's owner gave it ("Family PC"), as the owner's
/// devices show it: empty while it is in no fleet.
pub fn shown_self(fleet: &FleetDir, own: &Fingerprint) -> String {
    fleet
        .load()
        .ok()
        .flatten()
        .and_then(|f| f.roster.member_with(own).map(|m| m.shown().to_owned()))
        .unwrap_or_default()
}

/// The roster's names for `keys`, in their order, each once: a device the
/// roster does not list is left out.
pub fn names_of(fleet: &FleetDir, keys: &[Fingerprint]) -> Vec<String> {
    let Some(f) = fleet.load().ok().flatten() else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for key in keys {
        if let Some(member) = f.roster.member_with(key)
            && !names.contains(&member.name)
        {
            names.push(member.name.clone());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::fleet::{Role, RootKey, Roster};

    fn key(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    /// The owner's own devices, as `decide` takes them.
    fn own<const N: usize>(keys: [Fingerprint; N]) -> impl Iterator<Item = (Fingerprint, bool)> {
        keys.into_iter().map(|key| (key, false))
    }

    #[test]
    fn disconnect_others_leaves_a_guest_and_a_guest_counts_among_the_eight() {
        let open = [(key(1), false), (key(2), true), (key(3), false)];
        assert_eq!(decide(open.into_iter(), key(4), true), Some(vec![0, 2]));
        // A guest coming back takes its own place.
        assert_eq!(decide(open.into_iter(), key(2), false), Some(vec![1]));
        // Eight in all, guests among them.
        let full: Vec<(Fingerprint, bool)> =
            (1..=MAX_VIEWERS as u8).map(|n| (key(n), n > 5)).collect();
        assert_eq!(decide(full.iter().copied(), key(99), false), None);
    }

    #[test]
    fn a_device_joins_whoever_has_the_screen_open() {
        assert_eq!(decide(own([]), key(1), false), Some(vec![]));
        assert_eq!(decide(own([key(1)]), key(2), false), Some(vec![]));
    }

    #[test]
    fn the_same_device_coming_back_takes_its_own_place() {
        let open = [key(1), key(2)];
        assert_eq!(decide(own(open), key(2), false), Some(vec![1]));
    }

    #[test]
    fn only_a_device_that_asked_disconnects_the_others() {
        let open = [key(1), key(2), key(3)];
        assert_eq!(decide(own(open), key(4), false), Some(vec![]));
        assert_eq!(decide(own(open), key(4), true), Some(vec![0, 1, 2]));
    }

    #[test]
    fn a_full_screen_turns_away_all_but_a_device_already_there() {
        let open: Vec<(Fingerprint, bool)> =
            (1..=MAX_VIEWERS as u8).map(|n| (key(n), false)).collect();
        assert_eq!(decide(open.iter().copied(), key(99), false), None);
        // One of them reconnecting is not one more.
        assert_eq!(decide(open.iter().copied(), key(3), false), Some(vec![2]));
        // Disconnect Others makes room for itself.
        assert!(decide(open.iter().copied(), key(99), true).is_some());
    }

    // The roster decides at every check, a removal included.
    #[test]
    fn a_removed_viewer_loses_its_open_session() {
        let dir = std::env::temp_dir().join(format!(
            "pace-host-admission-{}-{}",
            std::process::id(),
            pace_protocol::now_micros()
        ));
        let fleet = FleetDir::new(dir.join("fleet"));
        let root = RootKey::generate().unwrap();
        let laptop = Fingerprint::from_bytes([2; 32]);
        let mut roster = Roster::new();
        roster.version = 1;
        roster
            .enroll("laptop", Role::Viewer, laptop, None, 0)
            .unwrap();
        fleet
            .create(&root.public(), &root.sign(&roster).unwrap())
            .unwrap();
        let own = Fingerprint::from_bytes([3; 32]);
        assert_eq!(not_admitted(&fleet, &laptop, &own), None);

        roster.version = 2;
        roster.remove("laptop");
        fleet.adopt(&root.sign(&roster).unwrap()).unwrap();
        assert!(matches!(
            not_admitted(&fleet, &laptop, &own),
            Some(why) if why.contains("removed")
        ));

        // A roster that cannot be read admits nobody, as in the
        // handshake.
        std::fs::write(dir.join("fleet").join("roster.json"), "not a roster").unwrap();
        assert!(matches!(
            not_admitted(&fleet, &laptop, &own),
            Some(why) if why.contains("cannot read")
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
