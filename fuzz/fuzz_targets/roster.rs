//! A roster and its removal statements as they arrive from a peer, before
//! anything trusts them (protocol sections 10.2, 10.3): the signed
//! envelope read and checked against a fleet's root key, the root a
//! roster only claims, a removal statement, and an offer checked against
//! the roster a device holds. Raw bytes: nothing here is signed by a key
//! the checks accept, so this covers what reads a document before its
//! signature does. `roster_signed` covers what comes after.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::{
    exchange,
    fleet::{self, Fleet, Roster, SignedRemoval},
};
use std::sync::OnceLock;

/// A fleet held here, its first roster signed by the run's root key.
fn held() -> &'static Fleet {
    static FLEET: OnceLock<Fleet> = OnceLock::new();
    FLEET.get_or_init(|| {
        let root = pace_fuzz::root_key();
        let signed = root.sign(&Roster::new()).expect("a roster signs");
        Fleet {
            root: root.public(),
            roster: root.public().verify(&signed).expect("its own roster"),
            signed,
            rivals: Vec::new(),
        }
    })
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let fleet = held();
    let _ = fleet.root.verify(text);
    let _ = fleet::claimed_root(text);
    let _ = fleet.check_offer(text);
    if let Ok(removal) = SignedRemoval::from_text(text) {
        let _ = removal.claimed();
        let _ = removal.verify(&fleet.root);
        let own = pace_fuzz::identity().fingerprint();
        let _ = fleet.removal_checked(&removal, &own);
        let _ = removal.to_text();
    }
    if let Ok(roster) = serde_json::from_str::<Roster>(text) {
        pace_fuzz::read_roster(&roster);
        let fleet = Fleet {
            root: fleet.root.clone(),
            roster,
            signed: fleet.signed.clone(),
            rivals: Vec::new(),
        };
        for member in &fleet.roster.members {
            for key in member.keys() {
                let _ = exchange::refusal(&fleet, &key, None);
                let _ = exchange::removed_here(&fleet, &key);
                let _ = fleet.statement_for(&key, "0000000000000000");
            }
        }
        let _ = fleet.standing(&[pace_fuzz::identity().fingerprint()]);
    }
});
