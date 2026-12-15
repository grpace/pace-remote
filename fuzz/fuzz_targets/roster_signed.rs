//! Rosters an admin device signed, as a device takes them from a peer
//! (protocol sections 10.2, 10.3, 10.7): checked against the roster it
//! holds, kept beside one signed apart, merged with it, written and read
//! back. Structure-aware: the fuzzer writes the rosters and the target
//! signs them with the fleet's root key, so they pass the signature check
//! and reach the code that only a signed roster gets to.
#![no_main]

use libfuzzer_sys::fuzz_target;
use pace_network::{
    exchange,
    fleet::{FleetDir, Roster},
};

fn roster(json: &str) -> Option<Roster> {
    serde_json::from_str(json).ok()
}

// The input's documents (`pace_fuzz::documents`): the roster held first,
// as JSON, then rosters offered after it, signed by the root key unless
// they do not read as a roster, in which case they are offered as they are.
fuzz_target!(|data: &[u8]| {
    let (_, docs) = pace_fuzz::documents(data);
    let Some((first, offers)) = docs.split_first() else {
        return;
    };
    let root = pace_fuzz::root_key();
    let dir = pace_fuzz::scratch().join("fleet");
    let _ = std::fs::remove_dir_all(&dir);
    let fleet_dir = FleetDir::new(&dir);
    let held = roster(first).unwrap_or_default();
    let Ok(signed) = root.sign(&held) else {
        return;
    };
    // What the root key signs, it must accept.
    let verified = root
        .public()
        .verify(&signed)
        .expect("a roster its own key signed");
    pace_fuzz::read_roster(&verified);
    if fleet_dir.create(&root.public(), &signed).is_err() {
        return;
    }
    for offer in offers.iter().take(4) {
        let document = match roster(offer) {
            Some(r) => match root.sign(&r) {
                Ok(signed) => signed,
                Err(_) => continue,
            },
            None => (*offer).to_owned(),
        };
        let Ok(Some(before)) = fleet_dir.load() else {
            panic!("a fleet written could not be read back");
        };
        let checked = before.check_offer(&document);
        if let Ok(after) = fleet_dir.adopt(&document) {
            {
                assert!(checked.is_ok(), "a roster adopted that its check refused");
                pace_fuzz::read_roster(&after.roster);
                let _ = (
                    after.digest(),
                    after.state(),
                    after.ahead_of(&before.state()),
                );
                let own = pace_fuzz::identity().fingerprint();
                let _ = exchange::removed_here(&after, &own);
                let _ = exchange::refusal(&after, &own, Some(&before.state()));
                for removal in &after.roster.removals {
                    let _ = after.removal_statement(removal, &own);
                }
            }
        }
        match fleet_dir.load() {
            Ok(Some(now)) => pace_fuzz::read_roster(&now.roster),
            other => panic!(
                "the fleet could not be read back after an offer: {:?}",
                other.err()
            ),
        }
    }
});
