use super::*;

fn key(n: u8) -> Fingerprint {
    Fingerprint::from_bytes([n; 32])
}

fn roster_with(version: u64) -> Roster {
    let mut roster = Roster::new();
    roster.version = version;
    roster.enroll("desk", Role::Host, key(1), None, 0).unwrap();
    roster
        .enroll("laptop", Role::Viewer, key(2), None, 0)
        .unwrap();
    roster
}

#[test]
fn a_forged_or_tampered_roster_is_refused() {
    let root = RootKey::generate().unwrap();
    let signed = root.sign(&roster_with(1)).unwrap();
    assert!(root.public().verify(&signed).is_ok());

    // Signed by another key that names itself as the root.
    let forger = RootKey::generate().unwrap();
    let forged = forger.sign(&roster_with(9)).unwrap();
    assert!(root.public().verify(&forged).is_err());

    // Signed by another key, but claiming to be our fleet's roster.
    let mut claims_ours = roster_with(9);
    claims_ours.root = root.public().to_base64();
    let envelope: Envelope = serde_json::from_str(&forger.sign(&claims_ours).unwrap()).unwrap();
    let mut body: Roster = serde_json::from_str(&envelope.roster).unwrap();
    body.root = root.public().to_base64();
    let swapped = serde_json::to_string(&Envelope {
        roster: serde_json::to_string(&body).unwrap(),
        signature: envelope.signature,
    })
    .unwrap();
    assert!(matches!(
        root.public().verify(&swapped),
        Err(FleetError::BadSignature)
    ));

    // Ours, with a viewer added after signing.
    let mut envelope: Envelope = serde_json::from_str(&signed).unwrap();
    envelope.roster = envelope
        .roster
        .replace(&key(2).to_string(), &key(7).to_string());
    let tampered = serde_json::to_string(&envelope).unwrap();
    assert!(matches!(
        root.public().verify(&tampered),
        Err(FleetError::BadSignature)
    ));
}

#[test]
fn a_group_change_is_taken_only_when_the_root_key_signed_it() {
    let dir = tempfile::tempdir().unwrap();
    let fleet_dir = FleetDir::new(dir.path());
    let root = RootKey::generate().unwrap();
    let mut roster = roster_with(1);
    roster.set_in_group("Lab", "desk", true).unwrap();
    let signed = root.sign(&roster).unwrap();
    fleet_dir.create(&root.public(), &signed).unwrap();

    // A group added, renamed or emptied after signing: refused, and the
    // roster held stays as it was.
    let mut envelope: Envelope = serde_json::from_str(&signed).unwrap();
    for (from, to) in [
        ("\"Lab\"", "\"Render Farm\""),
        (&*key(1).to_string(), &*key(7).to_string()),
        ("\"version\": 1", "\"version\": 2"),
    ] {
        let mut tampered = serde_json::from_str::<Envelope>(&signed).unwrap();
        tampered.roster = tampered.roster.replace(from, to);
        assert_ne!(tampered.roster, envelope.roster);
        let text = serde_json::to_string(&tampered).unwrap();
        assert!(matches!(
            root.public().verify(&text),
            Err(FleetError::BadSignature)
        ));
        assert!(fleet_dir.adopt(&text).is_err());
    }
    envelope.roster = envelope.roster.replace("\"groups\"", "\"groupz\"");
    assert!(
        fleet_dir
            .adopt(&serde_json::to_string(&envelope).unwrap())
            .is_err()
    );

    // A group change signed by another key, claiming this fleet.
    let forger = RootKey::generate().unwrap();
    let mut theirs = roster.clone();
    theirs.version = 2;
    theirs.rename_group("Lab", "Mine").unwrap();
    assert!(fleet_dir.adopt(&forger.sign(&theirs).unwrap()).is_err());
    let held = fleet_dir.load().unwrap().unwrap().roster;
    assert_eq!(held.groups, roster.groups);

    // Signed by the root key, newer: taken.
    let mut next = held.clone();
    next.version = 2;
    next.rename_group("Lab", "Render Farm").unwrap();
    fleet_dir.adopt(&root.sign(&next).unwrap()).unwrap();
    let held = fleet_dir.load().unwrap().unwrap().roster;
    assert_eq!(held.group("render farm").unwrap().computers, vec![key(1)]);
    assert!(held.group("Lab").is_none());
}

#[test]
fn an_older_or_equal_roster_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let fleet_dir = FleetDir::new(dir.path());
    let root = RootKey::generate().unwrap();
    fleet_dir
        .create(&root.public(), &root.sign(&roster_with(5)).unwrap())
        .unwrap();
    for version in [4, 5] {
        assert!(matches!(
            fleet_dir.adopt(&root.sign(&roster_with(version)).unwrap()),
            Err(FleetError::NotNewer { .. })
        ));
    }
    assert_eq!(fleet_dir.load().unwrap().unwrap().roster.version, 5);
    fleet_dir
        .adopt(&root.sign(&roster_with(6)).unwrap())
        .unwrap();
    assert_eq!(fleet_dir.load().unwrap().unwrap().roster.version, 6);
    // A newer roster from another fleet is refused too.
    let other = RootKey::generate().unwrap();
    assert!(
        fleet_dir
            .adopt(&other.sign(&roster_with(99)).unwrap())
            .is_err()
    );
}

/// The next roster from `before`, signed by the admin device `by`.
fn signed_by(root: &RootKey, before: &Roster, by: u8, change: impl FnOnce(&mut Roster)) -> String {
    let mut next = before.clone();
    change(&mut next);
    next.advance(before, &key(by));
    root.sign(&next).unwrap()
}

/// A device of a fleet at `roster`, in a folder of its own.
fn device(root: &RootKey, roster: &Roster) -> (tempfile::TempDir, FleetDir) {
    let dir = tempfile::tempdir().unwrap();
    let fleet = FleetDir::new(dir.path());
    fleet
        .create(&root.public(), &root.sign(roster).unwrap())
        .unwrap();
    (dir, fleet)
}

/// Two admin devices sign at the same moment, one removing a member and
/// the other adding one. Whichever reaches a device first, that device
/// refuses the removed key and admits the new one, and one roster
/// signed from the two settles it everywhere.
#[test]
fn two_admin_devices_signing_at_once_both_count() {
    let root = RootKey::generate().unwrap();
    let base = roster_with(1);
    let removal = signed_by(&root, &base, 10, |r| {
        r.remove("laptop");
    });
    let addition = signed_by(&root, &base, 20, |r| {
        r.enroll("phone", Role::Viewer, key(3), None, 0).unwrap();
    });
    for (first, second) in [(&removal, &addition), (&addition, &removal)] {
        let (_dir, host) = device(&root, &base);
        host.adopt(first).unwrap();
        let both = host.adopt(second).unwrap();
        assert!(!both.roster.admits_viewer(&key(2)), "the removal was lost");
        assert!(both.roster.is_removed(&key(2)));
        assert!(both.roster.admits_viewer(&key(3)), "the addition was lost");
        assert_eq!(both.rivals.len(), 1);
        // It survives a restart, and both are passed on.
        let again = host.load().unwrap().unwrap();
        assert!(!again.roster.admits_viewer(&key(2)));
        assert_eq!(again.documents().count(), 2);
        // Having both, neither is news.
        for held in [first, second] {
            assert!(matches!(host.adopt(held), Err(FleetError::NotNewer { .. })));
        }

        // An admin device signs what they say together: that is the
        // one roster from then on, and neither can come back.
        let settled = signed_by(&root, &again.roster, 10, |_| {});
        let one = host.adopt(&settled).unwrap();
        assert!(one.rivals.is_empty());
        assert!(!one.roster.admits_viewer(&key(2)));
        assert!(one.roster.admits_viewer(&key(3)));
        for old in [first, second] {
            assert!(matches!(host.adopt(old), Err(FleetError::NotNewer { .. })));
        }
    }

    // Two devices that took them in opposite orders agree exactly.
    let (_a, one) = device(&root, &base);
    let (_b, other) = device(&root, &base);
    one.adopt(&removal).unwrap();
    one.adopt(&addition).unwrap();
    other.adopt(&addition).unwrap();
    other.adopt(&removal).unwrap();
    let (one, other) = (one.load().unwrap().unwrap(), other.load().unwrap().unwrap());
    assert_eq!(one.roster, other.roster);
    assert_eq!(one.digest(), other.digest());
}

/// A higher version says nothing about having seen a change: a removal
/// survives another admin device's longer run of changes.
#[test]
fn a_removal_outlives_a_longer_run_of_changes_signed_apart() {
    let root = RootKey::generate().unwrap();
    let base = roster_with(1);
    let removal = signed_by(&root, &base, 10, |r| {
        r.remove("laptop");
    });
    let (_dir, other) = device(&root, &base);
    for n in 0..3 {
        let held = other.load().unwrap().unwrap().roster;
        let next = signed_by(&root, &held, 20, |r| {
            r.set_tailnet("desk", std::net::IpAddr::from([100, 64, 0, n]));
        });
        other.adopt(&next).unwrap();
    }
    let fleet = other.adopt(&removal).unwrap();
    assert!(fleet.roster.version > 2);
    assert!(!fleet.roster.admits_viewer(&key(2)));
    assert_eq!(
        fleet.roster.member("desk").unwrap().tailnet,
        Some(std::net::IpAddr::from([100, 64, 0, 2]))
    );

    // And the device it removed believes the root key's statement,
    // though its own roster is a later version that still lists it.
    let held = Fleet {
        root: root.public(),
        roster: other_roster(&root, &base),
        signed: root.sign(&other_roster(&root, &base)).unwrap(),
        rivals: Vec::new(),
    };
    let statement = root
        .public()
        .verify(&removal)
        .unwrap()
        .removal_for(&key(2))
        .unwrap()
        .clone();
    assert!(held.roster.version > 2 && held.roster.admits_viewer(&key(2)));
    held.removal_statement(&statement, &key(2)).unwrap();
}

/// A roster two versions on from `base` that never saw the removal.
fn other_roster(root: &RootKey, base: &Roster) -> Roster {
    let once = signed_by(root, base, 20, |r| {
        r.set_tailnet("desk", std::net::IpAddr::from([100, 64, 0, 1]));
    });
    let once = root.public().verify(&once).unwrap();
    let twice = signed_by(root, &once, 20, |r| {
        r.set_tailnet("desk", std::net::IpAddr::from([100, 64, 0, 2]));
    });
    root.public().verify(&twice).unwrap()
}

/// Each field of a member keeps the change made to it, and two
/// machines paired under one name both stay, with a name each.
#[test]
fn merging_keeps_each_change_to_a_member() {
    let root = RootKey::generate().unwrap();
    let mut base = roster_with(1);
    base.members[1].admin = true;
    let demoted = signed_by(&root, &base, 10, |r| {
        r.members[1].admin = false;
    });
    let renamed = signed_by(&root, &base, 20, |r| {
        r.members[1].name = "travel".into();
    });
    let (_dir, host) = device(&root, &base);
    host.adopt(&renamed).unwrap();
    let both = host.adopt(&demoted).unwrap();
    let member = both.roster.member_with(&key(2)).unwrap();
    assert_eq!(member.name, "travel");
    assert!(!member.admin, "the demotion was lost");

    let one = signed_by(&root, &base, 10, |r| {
        r.enroll("den", Role::Host, key(5), None, 0).unwrap();
    });
    let other = signed_by(&root, &base, 20, |r| {
        r.enroll("den", Role::Host, key(6), None, 0).unwrap();
    });
    let (_dir, host) = device(&root, &base);
    host.adopt(&one).unwrap();
    let both = host.adopt(&other).unwrap();
    assert!(both.roster.trusts_host(&key(5)) && both.roster.trusts_host(&key(6)));
    let mut names: Vec<_> = [key(5), key(6)]
        .iter()
        .map(|k| both.roster.member_with(k).unwrap().name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["den", "den-2"]);
}

/// Only the root key's rosters count, signed apart or not, and one
/// made before the fleet's first recovery code still counts under the
/// same key: it may hold a removal.
#[test]
fn a_roster_signed_apart_must_still_be_the_root_keys() {
    use crate::recovery::RecoveryCode;
    let root = RootKey::generate().unwrap();
    let base = roster_with(1);
    let (_dir, host) = device(&root, &base);
    let forger = RootKey::generate().unwrap();
    let forged = signed_by(&forger, &base, 66, |r| {
        r.enroll("thief", Role::Viewer, key(9), None, 0).unwrap();
    });
    assert!(host.adopt(&forged).is_err());
    assert!(host.load().unwrap().unwrap().rivals.is_empty());

    let code = RecoveryCode::from_secret([3; 18]).key();
    let first = code
        .succeed(1, &root.public(), &code.public(), 1)
        .set_by(&root)
        .unwrap();
    let with_code = signed_by(&root, &base, 10, |r| r.succession = vec![first]);
    let removal = signed_by(&root, &base, 20, |r| {
        r.remove("laptop");
    });
    host.adopt(&with_code).unwrap();
    let both = host.adopt(&removal).unwrap();
    assert!(!both.roster.admits_viewer(&key(2)));
    assert!(both.roster.recovery().is_some(), "the code was lost");
}

/// A key replaced on one admin device, while another changes the
/// fleet: both stand, and removing the computer on the other device
/// removes its new key too, or the removal would be undone by a key
/// nobody who removed it had heard of.
#[test]
fn a_key_change_is_followed_only_along_what_the_roster_says() {
    let mut roster = Roster::new();
    roster.rekeyed = vec![
        KeyChange {
            old: key(1),
            new: key(2),
        },
        KeyChange {
            old: key(2),
            new: key(3),
        },
        KeyChange {
            old: key(7),
            new: key(8),
        },
        KeyChange {
            old: key(8),
            new: key(7),
        },
    ];
    assert!(roster.key_became(&key(1), &key(2)));
    assert!(roster.key_became(&key(1), &key(3)));
    // Not backward, not to another computer's key, not to itself.
    assert!(!roster.key_became(&key(3), &key(1)));
    assert!(!roster.key_became(&key(1), &key(8)));
    assert!(!roster.key_became(&key(1), &key(1)));
    assert!(!roster.key_became(&key(9), &key(1)));
    // A cycle in a signed roster ends.
    assert!(!roster.key_became(&key(7), &key(1)));
    // Back from the key a computer holds now: the same changes.
    let mut back = roster.earlier_keys(&key(3));
    back.sort_by_key(|k| *k.as_bytes());
    assert_eq!(back, vec![key(1), key(2)]);
    assert!(roster.earlier_keys(&key(1)).is_empty());
    assert_eq!(roster.earlier_keys(&key(7)), vec![key(8)]);
}

#[test]
fn a_rekey_and_a_removal_signed_apart_both_count() {
    let root = RootKey::generate().unwrap();
    let mut base = roster_with(1);
    base.set_in_group("Lab", "desk", true).unwrap();
    let rekey = signed_by(&root, &base, 10, |r| r.rekey("desk", key(5), 0).unwrap());

    // A removal of another member.
    let removal = signed_by(&root, &base, 20, |r| {
        r.remove("laptop");
    });
    for (first, second) in [(&rekey, &removal), (&removal, &rekey)] {
        let (_dir, host) = device(&root, &base);
        host.adopt(first).unwrap();
        let both = host.adopt(second).unwrap();
        assert!(!both.roster.admits_viewer(&key(2)), "the removal was lost");
        assert!(both.roster.trusts_host(&key(5)), "the new key was lost");
        assert!(
            !both.roster.trusts_host(&key(1)),
            "the old key still counts"
        );
        assert_eq!(both.roster.members.len(), 1);
        assert_eq!(both.roster.group("Lab").unwrap().computers, vec![key(5)]);
    }

    // What the other device changed about that computer stays.
    let renamed = signed_by(&root, &base, 20, |r| {
        r.rename("desk", "studio", None).unwrap();
    });
    let (_dir, host) = device(&root, &base);
    host.adopt(&rekey).unwrap();
    let both = host.adopt(&renamed).unwrap();
    assert_eq!(both.roster.member_with(&key(5)).unwrap().name, "studio");
    assert_eq!(both.roster.members.len(), 2);

    // That very computer removed on the other device: neither of its
    // keys counts, in either order, and signing it settles that.
    let gone = signed_by(&root, &base, 20, |r| {
        r.remove("desk");
    });
    for (first, second) in [(&rekey, &gone), (&gone, &rekey)] {
        let (_dir, host) = device(&root, &base);
        host.adopt(first).unwrap();
        let both = host.adopt(second).unwrap();
        for old_or_new in [key(1), key(5)] {
            assert!(!both.roster.trusts_host(&old_or_new));
            assert!(both.roster.is_removed(&old_or_new));
        }
        assert!(both.roster.member("desk").is_none());
        assert!(both.roster.group("Lab").is_none());
        let settled = signed_by(&root, &both.roster, 10, |_| {});
        let one = host.adopt(&settled).unwrap();
        assert!(one.rivals.is_empty());
        assert!(!one.roster.trusts_host(&key(5)));
        assert!(one.roster.removal_for(&key(5)).is_some());
    }
}

#[test]
fn a_removed_key_is_refused() {
    let mut roster = roster_with(1);
    assert!(roster.admits_viewer(&key(2)));
    assert!(roster.trusts_host(&key(1)));
    // A host key is not a viewer key, and the other way around.
    assert!(!roster.admits_viewer(&key(1)));
    assert!(!roster.trusts_host(&key(2)));

    roster.remove("laptop").unwrap();
    assert!(!roster.admits_viewer(&key(2)));

    // The removed list wins even over a member entry that lists the key.
    roster.members[0].viewer = Some(key(1));
    roster.removed.push(key(1));
    assert!(!roster.admits_viewer(&key(1)));
    assert!(!roster.trusts_host(&key(1)));

    // A machine that rejoins with a new key loses its old one (a
    // join code typed on an admin, told to replace it).
    let mut roster = roster_with(1);
    roster
        .enroll("laptop", Role::Viewer, key(3), None, 0)
        .unwrap();
    assert!(roster.admits_viewer(&key(3)));
    assert!(!roster.admits_viewer(&key(2)));
}

/// What a refused device may believe, and what a host tells whom.
#[test]
fn only_the_root_keys_statement_tells_a_device_it_was_removed() {
    use pace_protocol::control::{Control, FleetState};
    let root = RootKey::generate().unwrap();
    let other = RootKey::generate().unwrap();
    let fleet_at = |roster: &Roster| Fleet {
        root: root.public(),
        roster: root.public().verify(&root.sign(roster).unwrap()).unwrap(),
        signed: root.sign(roster).unwrap(),
        rivals: Vec::new(),
    };
    let held = fleet_at(&roster_with(4));
    let mut removing = roster_with(5);
    removing.remove("laptop");

    // A removed key stays removed: enrolling it again is refused, under its old name or
    // any other, and so is pairing it.
    let mut back = removing.clone();
    for name in ["laptop", "other"] {
        assert!(matches!(
            back.enroll(name, Role::Viewer, key(2), None, 0),
            Err(FleetError::KeyRemoved(k)) if k == key(2)
        ));
    }
    assert!(matches!(
        back.pair("laptop", key(7), Some(key(2)), None, true, 0),
        Err(FleetError::KeyRemoved(_))
    ));
    assert_eq!(back, removing);

    // Standing: by a listed key a member, by removed keys removed.
    let after = fleet_at(&removing);
    assert_eq!(after.standing(&[key(1)]), Standing::Member("desk".into()));
    assert!(matches!(after.standing(&[key(2)]), Standing::Removed(_)));
    assert_eq!(after.standing(&[key(9)]), Standing::NotListed);
    // A machine with one key listed is a member whatever its other is.
    assert_eq!(
        after.standing(&[key(2), key(1)]),
        Standing::Member("desk".into())
    );

    // What the host says: the root key's statement of that key's
    // removal, and nothing else, to a removed key that names this
    // fleet; words to one that names none or another, or whose removal
    // has no statement yet; nothing to a key it
    // does not remove.
    let ours = Some(FleetState {
        id: after.id(),
        roster_version: 4,
        digest: String::new(),
    });
    let theirs = Some(FleetState {
        id: "0123456789abcdef".into(),
        roster_version: 4,
        digest: String::new(),
    });
    let Some(Control::Removed { signed: told }) =
        crate::exchange::refusal(&after, &key(2), ours.as_ref())
    else {
        panic!("no statement for a removed key");
    };
    // Not the roster: no member, no other key, no address.
    assert!(
        !told.contains("desk") && !told.contains("members"),
        "{told}"
    );
    assert!(!told.contains(&key(1).to_string()), "{told}");
    let statement = SignedRemoval::from_text(&told).unwrap();
    let st = held.removal_statement(&statement, &key(2)).unwrap();
    assert_eq!((st.keys, st.version, st.replaced), (vec![key(2)], 5, false));
    // It says nothing for another key, and nothing under another root.
    assert!(matches!(
        held.removal_statement(&statement, &key(1)),
        Err(FleetError::DoesNotRemove)
    ));
    let forged = other
        .sign_removal(&RemovalStatement {
            fleet: held.id(),
            keys: vec![key(2)],
            version: 9,
            replaced: false,
            clock: Default::default(),
        })
        .unwrap();
    assert!(held.removal_statement(&forged, &key(2)).is_err());
    // A statement older than a roster held that still lists the key
    // (one an older admin enrolled again) does not overrule it.
    let newer = fleet_at(&roster_with(6));
    assert!(matches!(
        newer.removal_statement(&statement, &key(2)),
        Err(FleetError::NotNewer { .. })
    ));
    let mut unstated = after.clone();
    unstated.roster.removals.clear();
    assert!(matches!(
        crate::exchange::refusal(&unstated, &key(2), ours.as_ref()),
        Some(Control::Bye { .. })
    ));
    for hello in [None, theirs.as_ref()] {
        assert!(matches!(
            crate::exchange::refusal(&after, &key(2), hello),
            Some(Control::Bye { .. })
        ));
    }
    assert_eq!(
        crate::exchange::refusal(&after, &key(1), ours.as_ref()),
        None
    );
    assert_eq!(
        crate::exchange::refusal(&after, &key(9), ours.as_ref()),
        None
    );
}

/// What a machine a take-over left out may believe: the new root key's
/// statement of its removal, through the chain from the root key it
/// holds, and nothing that someone without the recovery code made.
#[test]
fn only_the_recovery_code_tells_a_machine_a_take_over_left_it_out() {
    use crate::recovery::RecoveryCode;
    use pace_protocol::control::{Control, FleetState};
    let fleet_at = |root: &RootKey, roster: &Roster| {
        let signed = root.sign(roster).unwrap();
        Fleet {
            root: root.public(),
            roster: root.public().verify(&signed).unwrap(),
            signed,
            rivals: Vec::new(),
        }
    };
    let (old, new, thief) = (
        RootKey::generate().unwrap(),
        RootKey::generate().unwrap(),
        RootKey::generate().unwrap(),
    );
    let (code, next, wrong) = (
        RecoveryCode::from_secret([7; 18]),
        RecoveryCode::from_secret([8; 18]),
        RecoveryCode::from_secret([9; 18]),
    );
    let first = code
        .key()
        .succeed(1, &old.public(), &code.key().public(), 1)
        .set_by(&old)
        .unwrap();
    let mut before = roster_with(4);
    before.succession.push(first.clone());
    let held = fleet_at(&old, &before);

    // The owner's take-over: the code names a new root key, which
    // signs a roster without laptop (key 2).
    let taken_over = |successor: SignedSuccession| {
        let mut roster = before.clone();
        roster.version = 5;
        roster.remove("laptop").unwrap();
        roster.succession.push(successor);
        fleet_at(&new, &roster)
    };
    let after = taken_over(
        code.key()
            .succeed(2, &new.public(), &code.key().public(), 2),
    );
    let hello = FleetState {
        id: held.id(),
        roster_version: 4,
        digest: String::new(),
    };
    let Some(Control::Removed { signed: told }) =
        crate::exchange::refusal(&after, &key(2), Some(&hello))
    else {
        panic!("no statement for a machine the take-over left out");
    };
    assert!(!told.contains("desk"), "{told}");
    let statement = SignedRemoval::from_text(&told).unwrap();
    let (st, how) = held.removal_checked(&statement, &key(2)).unwrap();
    assert_eq!((st.keys, st.version), (vec![key(2)], 5));
    assert_eq!(
        how,
        Some(TakenOver {
            fleet: after.id(),
            new_code: false,
            time: 2,
        })
    );
    // The same statement without the chain is the new key's word
    // alone, which this machine has no reason to believe.
    let mut bare = statement.clone();
    bare.succession.clear();
    assert!(matches!(
        held.removal_checked(&bare, &key(2)),
        Err(FleetError::BadSignature)
    ));
    // Made by someone with the old root key and no code: a link
    // signed by another recovery key, or another chain from the start.
    let forge = |chain: Vec<SignedSuccession>| {
        let mut forged = thief
            .sign_removal(&RemovalStatement {
                fleet: thief.public().fleet_id(),
                keys: vec![key(2)],
                version: 5,
                replaced: false,
                clock: Default::default(),
            })
            .unwrap();
        forged.succession = chain;
        held.removal_checked(&forged, &key(2))
    };
    assert!(
        forge(vec![
            first.clone(),
            wrong
                .key()
                .succeed(2, &thief.public(), &wrong.key().public(), 2),
        ])
        .is_err()
    );
    assert!(matches!(
        forge(vec![
            wrong
                .key()
                .succeed(1, &old.public(), &wrong.key().public(), 1)
                .set_by(&old)
                .unwrap(),
            wrong
                .key()
                .succeed(2, &thief.public(), &wrong.key().public(), 2),
        ]),
        Err(FleetError::OtherRecovery)
    ));
    // The owner's real chain beside a statement its new key did not
    // sign.
    assert!(matches!(
        forge(after.roster.succession.clone()),
        Err(FleetError::BadSignature)
    ));
    // A take-over that also made a new code says so: the code this
    // machine's fleet had no longer takes it back.
    let renewed = taken_over(
        code.key()
            .succeed(2, &new.public(), &next.key().public(), 3),
    );
    let Some(signed) = renewed.statement_for(&key(2), &held.id()) else {
        panic!("no statement");
    };
    let (_, how) = held.removal_checked(&signed, &key(2)).unwrap();
    assert!(how.is_some_and(|t| t.new_code));
    // A caller that names neither fleet is told in words only.
    assert!(after.statement_for(&key(2), "0123456789abcdef").is_none());

    // Kept, it stays believed: the machine counts itself removed, and
    // says how, after loading its fleet again.
    let dir = tempfile::tempdir().unwrap();
    let fleet_dir = FleetDir::new(dir.path());
    fleet_dir.create(&old.public(), &held.signed).unwrap();
    assert!(fleet_dir.take_removal(&bare, &[key(2)]).is_err());
    fleet_dir.take_removal(&statement, &[key(2)]).unwrap();
    let Some(Standing::Removed(removal)) = fleet_dir.standing(&[key(2)]).unwrap() else {
        panic!("not removed after the statement");
    };
    assert_eq!(removal.name.as_deref(), Some("laptop"));
    assert!(removal.taken_over.is_some_and(|t| !t.new_code));
}

/// A machine taken out when the root key was replaced is told with
/// proof it can check, however far behind it is. The device that
/// replaces the key states the removal under the key it replaces,
/// which a machine one key behind holds. A machine two keys behind
/// (it missed the replacement before) holds neither that key nor the
/// newest, and was told its proof did not show the removal.
#[test]
fn a_machine_two_keys_behind_is_told_a_rotation_removed_it() {
    use crate::recovery::RecoveryCode;
    let fleet_at = |root: &RootKey, roster: &Roster| {
        let signed = root.sign(roster).unwrap();
        Fleet {
            root: root.public(),
            roster: root.public().verify(&signed).unwrap(),
            signed,
            rivals: Vec::new(),
        }
    };
    let (first_key, second_key, third_key, thief) = (
        RootKey::generate().unwrap(),
        RootKey::generate().unwrap(),
        RootKey::generate().unwrap(),
        RootKey::generate().unwrap(),
    );
    let code = RecoveryCode::from_secret([7; 18]);
    let named = |seq, root: &RootKey| {
        code.key()
            .succeed(seq, &root.public(), &code.key().public(), seq)
    };
    // The machine's own view: the fleet under its first key, from
    // before the code was made, and from after.
    let before_code = fleet_at(&first_key, &roster_with(4));
    let mut with_code = roster_with(4);
    with_code.version = 5;
    with_code
        .succession
        .push(named(1, &first_key).set_by(&first_key).unwrap());
    let held = fleet_at(&first_key, &with_code);

    // The key is replaced once, with nobody taken out; and again,
    // with laptop (key 2) taken out, stated under the key replaced.
    let mut once = with_code.clone();
    once.version = 6;
    once.succession.push(named(2, &second_key));
    let mut twice = once.clone();
    twice.version = 7;
    twice.remove("laptop").unwrap();
    for (keys, replaced) in std::mem::take(&mut twice.removing) {
        let statement = RemovalStatement {
            fleet: second_key.public().fleet_id(),
            keys,
            version: 7,
            replaced,
            clock: Default::default(),
        };
        twice
            .removals
            .push(second_key.sign_removal(&statement).unwrap());
    }
    twice.succession.push(named(3, &third_key));
    let now = fleet_at(&third_key, &twice);

    for behind in [&held, &before_code] {
        let told = now
            .statement_for(&key(2), &behind.id())
            .expect("a statement for a machine two keys behind");
        let (statement, how) = behind.removal_checked(&told, &key(2)).unwrap();
        assert_eq!((statement.keys, statement.version), (vec![key(2)], 7));
        // And it learns where the fleet is now, and that the fleet's
        // one code still takes it back: also on a machine whose
        // roster is from before there was a code.
        let how = how.unwrap();
        assert_eq!(how.fleet, now.id());
        assert!(!how.new_code);
        // Without the chain it is a key's word this machine never
        // held; and the same chain does nothing for a statement that
        // none of the fleet's keys signed.
        let mut bare = told.clone();
        bare.succession.clear();
        assert!(behind.removal_checked(&bare, &key(2)).is_err());
        let mut forged = thief
            .sign_removal(&RemovalStatement {
                fleet: thief.public().fleet_id(),
                keys: vec![key(2)],
                version: 7,
                replaced: false,
                clock: Default::default(),
            })
            .unwrap();
        forged.succession = told.succession.clone();
        assert!(matches!(
            behind.removal_checked(&forged, &key(2)),
            Err(FleetError::BadSignature)
        ));
    }
    // A machine one key behind checks it against the key it holds.
    let one_behind = fleet_at(&second_key, &once);
    let told = now.statement_for(&key(2), &one_behind.id()).unwrap();
    assert!(one_behind.removal_checked(&told, &key(2)).is_ok());

    // Where the last step did make a new code, a machine from before
    // any code is told so too: the first code is not the last.
    let next = RecoveryCode::from_secret([8; 18]);
    let mut renewed = twice.clone();
    renewed.succession.pop();
    renewed.succession.push(
        code.key()
            .succeed(3, &third_key.public(), &next.key().public(), 3),
    );
    let renewed = fleet_at(&third_key, &renewed);
    let told = renewed.statement_for(&key(2), &before_code.id()).unwrap();
    let (_, how) = before_code.removal_checked(&told, &key(2)).unwrap();
    assert!(how.unwrap().new_code);
}

#[test]
fn pairing_never_takes_another_machines_keys_unasked() {
    let mut roster = Roster::new();
    roster
        .enroll("ubuntu", Role::Host, key(1), None, 0)
        .unwrap();
    roster
        .enroll("ubuntu", Role::Viewer, key(2), None, 0)
        .unwrap();
    roster
        .enroll("phone", Role::Viewer, key(3), None, 0)
        .unwrap();

    // A second machine called ubuntu (any case), with keys of its own.
    let clash = roster
        .pairing_clash("Ubuntu", key(4), Some(key(5)))
        .unwrap();
    assert_eq!(
        (clash.name.as_str(), clash.host, clash.viewer),
        ("ubuntu", true, true)
    );
    // Its host key alone clashes too, and its viewing key alone.
    assert!(roster.pairing_clash("ubuntu", key(4), None).unwrap().host);
    let viewer_only = roster
        .pairing_clash("ubuntu", key(1), Some(key(5)))
        .unwrap();
    assert!(!viewer_only.host && viewer_only.viewer);

    // The same machine again: nothing replaced.
    assert_eq!(roster.pairing_clash("ubuntu", key(1), Some(key(2))), None);
    assert_eq!(roster.pairing_clash("ubuntu", key(1), None), None);
    // A new name: nothing replaced.
    assert_eq!(roster.pairing_clash("ubuntu-2", key(4), Some(key(5))), None);
    // A viewing device in the fleet that starts to share: its first
    // host key, and the viewing key it has.
    assert_eq!(roster.pairing_clash("phone", key(6), Some(key(3))), None);
    // A viewing key the fleet admits under another name is left where
    // it is, so it replaces nothing here.
    assert_eq!(roster.pairing_clash("ubuntu", key(1), Some(key(3))), None);
    // A member with no viewing key gains one.
    roster.enroll("desk", Role::Host, key(7), None, 0).unwrap();
    assert_eq!(roster.pairing_clash("desk", key(7), Some(key(8))), None);
}

#[test]
fn replacing_a_member_refuses_both_of_its_keys() {
    let mut roster = Roster::new();
    roster
        .enroll("studio", Role::Host, key(1), None, 0)
        .unwrap();
    roster
        .enroll("studio", Role::Viewer, key(2), None, 0)
        .unwrap();

    // Another machine takes the name with a host key only: the old
    // machine can neither be opened nor open anything.
    let mut replaced = roster.clone();
    replaced
        .pair("studio", key(4), None, None, true, 1)
        .unwrap();
    assert!(replaced.trusts_host(&key(4)));
    assert!(!replaced.trusts_host(&key(1)));
    assert!(!replaced.admits_viewer(&key(2)));
    assert!(replaced.is_removed(&key(1)) && replaced.is_removed(&key(2)));
    assert_eq!(replaced.member("studio").unwrap().viewer, None);

    // With a viewing key of its own, that one is admitted instead.
    let mut replaced = roster.clone();
    replaced
        .pair("studio", key(4), Some(key(5)), None, true, 1)
        .unwrap();
    assert!(replaced.admits_viewer(&key(5)) && !replaced.admits_viewer(&key(2)));

    // The same machine with a new host key keeps its viewing key.
    let mut replaced = roster.clone();
    replaced
        .pair("studio", key(4), Some(key(2)), None, true, 1)
        .unwrap();
    assert!(replaced.admits_viewer(&key(2)) && !replaced.is_removed(&key(2)));
    assert!(replaced.is_removed(&key(1)));
    // The root key's statement for the old host key says "replaced".
    let root = RootKey::generate().unwrap();
    let signed = root
        .public()
        .verify(&root.sign(&replaced).unwrap())
        .unwrap();
    let statement = signed.removal_for(&key(1)).unwrap();
    assert!(statement.verify(&root.public()).unwrap().replaced);
    assert!(signed.removal_for(&key(2)).is_none());
    // A machine taken out whole: one statement names both its keys,
    // so whichever of them hears of it, the machine learns it.
    let mut removed = roster.clone();
    removed.remove("studio").unwrap();
    let signed = root.public().verify(&root.sign(&removed).unwrap()).unwrap();
    let st = signed
        .removal_for(&key(2))
        .unwrap()
        .verify(&root.public())
        .unwrap();
    assert_eq!((st.keys, st.replaced), (vec![key(1), key(2)], false));

    // Not replacing: a member gaining a host key keeps what it had.
    let mut gained = Roster::new();
    gained
        .enroll("phone", Role::Viewer, key(3), None, 0)
        .unwrap();
    gained
        .pair("phone", key(6), Some(key(3)), None, false, 1)
        .unwrap();
    assert!(gained.admits_viewer(&key(3)) && gained.trusts_host(&key(6)));
}

/// What a host's handshake goes by (`Watched`) is the folder as it is,
/// though it does not read it: a device this process's newer roster
/// removes is refused by the very next decision, a roster another
/// program wrote is seen within a moment, and a folder that cannot be
/// read admits nobody.
#[test]
fn a_watched_folder_refuses_as_the_folder_itself_would() {
    let root = RootKey::generate().unwrap();
    let base = roster_with(1);
    let admits = |watched: &Watched, n: u8| watched.decide(|f| f.roster.admits_viewer(&key(n)));
    let soon = |what: &dyn Fn() -> bool| {
        let until = std::time::Instant::now() + LOOK_EVERY * 10;
        while !what() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        what()
    };

    // Outside a fleet nobody is admitted; joining one is seen at once.
    let dir = tempfile::tempdir().unwrap();
    let fleet = FleetDir::new(dir.path());
    let watched = fleet.watched();
    assert!(!admits(&watched, 2));
    fleet
        .create(&root.public(), &root.sign(&base).unwrap())
        .unwrap();
    assert!(admits(&watched, 2));
    assert!(!admits(&watched, 9), "a key the roster does not list");

    // A removal this process takes: refused by the next decision, with
    // no wait for the watching thread.
    let removal = signed_by(&root, &base, 10, |r| {
        r.remove("laptop");
    });
    fleet.adopt(&removal).unwrap();
    assert!(!admits(&watched, 2), "a removed device was let through");
    assert!(watched.decide(|f| f.roster.is_removed(&key(2))));

    // A roster another program of this machine wrote (the files change
    // under this process, which is told nothing).
    let (_other, elsewhere) = device(&root, &base);
    let watched = elsewhere.watched();
    assert!(admits(&watched, 2));
    let (_theirs, theirs) = device(&root, &base);
    theirs.adopt(&removal).unwrap();
    for name in ["roster.json", "removals.json"] {
        std::fs::copy(theirs.path().join(name), elsewhere.path().join(name)).unwrap();
    }
    assert!(
        soon(&|| !admits(&watched, 2)),
        "a removal another program took was never seen"
    );

    // A roster that cannot be read, or that the root key did not sign,
    // admits nobody: not even those the last good one listed.
    assert!(watched.decide(|f| f.roster.trusts_host(&key(1))));
    let forged = RootKey::generate().unwrap().sign(&base).unwrap();
    std::fs::write(elsewhere.path().join("roster.json"), forged).unwrap();
    assert!(
        soon(&|| !watched.decide(|_| true)),
        "a roster the root key did not sign still admitted someone"
    );
    assert!(!admits(&watched, 2));
    std::fs::write(elsewhere.path().join("roster.json"), "not a roster").unwrap();
    std::thread::sleep(LOOK_EVERY * 3);
    assert!(!watched.decide(|_| true));
}

/// The first statement of a chain: `code` made the fleet's by `root`.
fn code_set(code: &crate::recovery::RecoveryCode, root: &RootKey) -> SignedSuccession {
    let key = code.key();
    key.succeed(1, &root.public(), &key.public(), 1)
        .set_by(root)
        .unwrap()
}

/// Once a device holds a recovery code's chain, only that code changes
/// it. The root key goes on signing rosters, and whoever took a copy of
/// it signs what they like: none of it shortens the chain, puts another
/// in its place, or has the device let go of the roster that carries it.
/// A roster another admin device signed before it heard of the code is
/// still taken, beside the one that has it.
#[test]
fn nothing_the_root_key_signs_lets_go_of_a_pinned_recovery_code() {
    use crate::recovery::RecoveryCode;
    let root = RootKey::generate().unwrap();
    let code = RecoveryCode::from_secret([1; 18]);
    let owner = code.key();
    let base = roster_with(1);
    let first = code_set(&code, &root);
    let with_code = signed_by(&root, &base, 10, |r| r.succession = vec![first.clone()]);
    let pinned = root.public().verify(&with_code).unwrap();
    let code_of = |host: &FleetDir| {
        let recovery = host.load().unwrap().unwrap().roster.recovery();
        recovery.map(|key| key.to_base64())
    };

    // An admin device that had not heard of the code signed apart from
    // the roster that made it: taken beside it, whichever came first.
    let apart = signed_by(&root, &base, 20, |r| {
        r.enroll("phone", Role::Viewer, key(3), None, 0).unwrap();
    });
    for (one, other) in [(&with_code, &apart), (&apart, &with_code)] {
        let (_dir, host) = device(&root, &base);
        host.adopt(one).unwrap();
        let both = host.adopt(other).unwrap();
        assert_eq!(both.rivals.len(), 1);
        assert_eq!(both.roster.recovery(), Some(owner.public()));
        assert!(both.roster.admits_viewer(&key(3)));
        assert_eq!(code_of(&host), Some(owner.public().to_base64()));
    }

    // Signed after the roster with the code, its clock says, and without
    // the code. Whatever the clock says, it is not what that roster is
    // let go of for: it is held beside it, as one signed apart, and the
    // code stays, here and when the folder is read again.
    let (_dir, host) = device(&root, &base);
    host.adopt(&with_code).unwrap();
    let stripped = signed_by(&root, &pinned, 30, |r| {
        r.succession.clear();
        r.enroll("tablet", Role::Viewer, key(4), None, 0).unwrap();
    });
    let both = host.adopt(&stripped).unwrap();
    assert_eq!(both.roster.recovery(), Some(owner.public()));
    assert_eq!(both.rivals, vec![with_code.clone()]);
    assert!(both.roster.admits_viewer(&key(4)));
    assert_eq!(code_of(&host), Some(owner.public().to_base64()));
    // The same roster with the code's statement in it, less the root
    // key's signature on that statement, would take its place by the
    // clock and the chain alike. No device that has yet to pin the code
    // could check it, so this one does not take it either.
    let unsigned = signed_by(&root, &pinned, 30, |r| {
        r.succession[0].root_signature = None;
    });
    assert!(matches!(
        host.adopt(&unsigned),
        Err(FleetError::BadSignature)
    ));
    let held = host.load().unwrap().unwrap();
    assert_eq!(held.rivals, vec![with_code.clone()]);
    // And the roster with the code is news to a device that took the
    // other first, though the other's clock is ahead of it.
    let (_dir, late) = device(&root, &base);
    late.adopt(&stripped).unwrap();
    assert_eq!(code_of(&late), None);
    late.adopt(&with_code).unwrap();
    assert_eq!(code_of(&late), Some(owner.public().to_base64()));

    // So a code of their own, which the root key alone can start on a
    // device with none, finds the owner's in its place: the root key it
    // names is not followed.
    let theirs = RecoveryCode::from_secret([9; 18]);
    let (their_key, their_root) = (theirs.key(), RootKey::generate().unwrap());
    let stripped = root.public().verify(&stripped).unwrap();
    let mut taken = stripped.clone();
    taken.remove("laptop");
    taken.succession = vec![
        code_set(&theirs, &root),
        their_key.succeed(2, &their_root.public(), &their_key.public(), 2),
    ];
    taken.advance(&stripped, &key(30));
    assert!(matches!(
        host.adopt(&their_root.sign(&taken).unwrap()),
        Err(FleetError::OtherRecovery)
    ));
    assert_eq!(host.load().unwrap().unwrap().root, root.public());

    // A new code made with the first, under the same root key. A roster
    // signed after it that goes back to the first code is refused; one
    // signed apart from it, by an admin device that had not heard, is
    // taken beside it; and the new code is the fleet's all along.
    let renewed_key = RecoveryCode::from_secret([2; 18]).key();
    let renewed = signed_by(&root, &pinned, 10, |r| {
        let renew = owner.succeed(2, &root.public(), &renewed_key.public(), 2);
        r.succession.push(renew);
    });
    host.adopt(&renewed).unwrap();
    let renewed_signed = renewed;
    let renewed = root.public().verify(&renewed_signed).unwrap();
    let back = signed_by(&root, &renewed, 30, |r| r.succession.truncate(1));
    let both = host.adopt(&back).unwrap();
    assert_eq!(both.roster.recovery(), Some(renewed_key.public()));
    assert!(both.documents().any(|held| held == renewed_signed));
    let apart = signed_by(&root, &pinned, 20, |r| {
        r.enroll("phone", Role::Viewer, key(3), None, 0).unwrap();
    });
    let both = host.adopt(&apart).unwrap();
    assert!(both.roster.admits_viewer(&key(3)));
    assert!(both.documents().any(|held| held == renewed_signed));
    assert_eq!(code_of(&host), Some(renewed_key.public().to_base64()));

    // The owner's code still names the next root key here, and the
    // device follows it.
    let new_root = RootKey::generate().unwrap();
    let mut next = both.roster.clone();
    let rotate = renewed_key.succeed(3, &new_root.public(), &renewed_key.public(), 3);
    next.succession.push(rotate);
    next.advance(&both.roster, &key(10));
    let followed = host.adopt(&new_root.sign(&next).unwrap()).unwrap();
    assert_eq!(followed.root, new_root.public());
    assert!(followed.rivals.is_empty());
}

/// A device holds only so many rosters signed apart. The one that
/// carries the recovery code's chain is never the one it lets go of to
/// make room, however many came after it and at whatever versions:
/// when it takes them, and when it reads its folder again.
#[test]
fn a_pinned_recovery_code_outlives_more_rosters_than_a_device_holds() {
    use crate::recovery::RecoveryCode;
    let root = RootKey::generate().unwrap();
    let code = RecoveryCode::from_secret([1; 18]);
    let base = roster_with(1);
    let with_code = signed_by(&root, &base, 10, |r| {
        r.succession = vec![code_set(&code, &root)];
    });
    let (_dir, host) = device(&root, &base);
    host.adopt(&with_code).unwrap();

    let mut apart = Vec::new();
    for n in 0..MAX_HEADS as u8 + 4 {
        let mut rival = base.clone();
        rival.set_tailnet("desk", IpAddr::from([100, 64, 0, n]));
        rival.version = 10 + u64::from(n);
        rival.clock = Clock::from([(format!("apart-{n:02}"), rival.version)]);
        apart.push(root.sign(&rival).unwrap());
        let fleet = host.adopt(apart.last().unwrap()).unwrap();
        assert_eq!(fleet.roster.recovery(), Some(code.key().public()));
        assert!(fleet.documents().count() <= MAX_HEADS);
    }
    let again = host.load().unwrap().unwrap();
    assert_eq!(again.roster.recovery(), Some(code.key().public()));
    assert!(again.documents().any(|held| held == with_code));

    // A folder left holding more than fit (a write that was stopped).
    apart.push(with_code.clone());
    host.write("rivals.json", &serde_json::to_string(&apart).unwrap())
        .unwrap();
    let again = host.load().unwrap().unwrap();
    assert_eq!(again.documents().count(), MAX_HEADS);
    assert_eq!(again.roster.recovery(), Some(code.key().public()));
}

/// A member's name goes on into what people type and other programs read
/// (this device's SSH settings), so it is held to what a name can be
/// where it enters a roster and where a roster enters a device: one with
/// any other name is refused whole, though the root key signed it.
#[test]
fn a_roster_with_a_name_no_member_can_have_is_refused() {
    let root = RootKey::generate().unwrap();
    let (_dir, host) = device(&root, &roster_with(1));
    let long = "a".repeat(33);
    for name in [
        "desk\n    ProxyCommand sh",
        "desk two",
        "",
        "caf\u{e9}",
        &long,
    ] {
        let mut roster = roster_with(2);
        assert!(matches!(
            roster.enroll(name, Role::Host, key(5), None, 0),
            Err(FleetError::BadName)
        ));
        roster.members[0].name = name.to_owned();
        let signed = root.sign(&roster).unwrap();
        assert!(matches!(
            root.public().verify(&signed),
            Err(FleetError::Malformed(_))
        ));
        assert!(host.adopt(&signed).is_err());
    }
    assert_eq!(host.load().unwrap().unwrap().roster.version, 1);
    host.adopt(&root.sign(&roster_with(2)).unwrap()).unwrap();
}

/// What a person typed for a device's name travels in the signed roster:
/// a rename to a label signs and verifies, merges with the name, and a
/// roster whose label carries what a name can't show is refused whole.
#[test]
fn a_label_is_signed_with_its_name_and_held_to_what_a_name_can_show() {
    let root = RootKey::generate().unwrap();
    let mut roster = roster_with(2);
    let was = roster.members[0].name.clone();
    roster
        .rename(&was, "moms-iphone", Some("Mom's iPhone"))
        .unwrap();
    assert_eq!(roster.members[0].shown(), "Mom's iPhone");
    let signed = root.sign(&roster).unwrap();
    let read = root.public().verify(&signed).unwrap();
    assert_eq!(read.members[0].label.as_deref(), Some("Mom's iPhone"));
    assert_eq!(read.members[0].name, "moms-iphone");
    // A label that only repeats the name is not kept.
    roster
        .set_label("moms-iphone", Some("moms-iphone"))
        .unwrap();
    assert_eq!(roster.members[0].label, None);
    for bad in [
        "Mom\u{202e}s",
        "two\nlines",
        " lead",
        &"x".repeat(LABEL_MAX + 1),
    ] {
        // What is typed is trimmed first; a roster must hold it trimmed.
        if bad.trim() == bad {
            assert!(roster.set_label("moms-iphone", Some(bad)).is_err());
        }
        let mut forged = roster_with(2);
        forged.members[0].label = Some(bad.to_owned());
        assert!(matches!(
            root.public().verify(&root.sign(&forged).unwrap()),
            Err(FleetError::Malformed(_))
        ));
    }
}

/// A host-only computer's key opens nothing, whatever another admin device
/// signed meanwhile, and whatever release signed the list last.
#[test]
fn a_host_only_computers_key_opens_nothing() {
    let root = RootKey::generate().unwrap();
    let mut base = Roster::new();
    base.enroll("desk", Role::Viewer, key(1), None, 0).unwrap();
    base.enroll("laptop", Role::Viewer, key(2), None, 0)
        .unwrap();
    base.pair("shop", key(3), Some(key(4)), None, false, 0)
        .unwrap();
    for name in ["desk", "laptop", "shop"] {
        base.members
            .iter_mut()
            .find(|m| m.name == name)
            .unwrap()
            .admin = true;
    }
    base.version = 1;
    let (_kept, dir) = device(&root, &base);
    let held = dir.load().unwrap().unwrap().roster;
    assert!(held.admits_viewer(&key(4)));

    // Two admin devices at the same moment: one makes it host only, the
    // other renames it and offers it the fleet key.
    let host_only = signed_by(&root, &held, 1, |r| {
        assert!(r.set_host_only("shop", true).unwrap());
    });
    let apart = signed_by(&root, &held, 2, |r| {
        r.rename("shop", "counter", None).unwrap();
        r.members[2].key_offer = Some("127.0.0.1:1".parse().unwrap());
    });
    dir.adopt(&host_only).unwrap();
    let now = dir.adopt(&apart).unwrap().roster;
    let shop = now.member("counter").unwrap();
    assert!(shop.is_host_only() && !shop.admin && shop.key_offer.is_none());
    assert!(!now.admits_viewer(&key(4)) && now.holds_back(&key(4)));
    assert!(now.trusts_host(&key(3)));
    // It looks after its own guests, and no other computer's.
    assert!(now.looks_after(&key(4), &key(3)));
    assert!(!now.looks_after(&key(4), &key(9)));
    assert_eq!(now.member_holding(&key(4)).unwrap().name, "counter");

    // Let to open them again, with the key it had.
    let mut allowed = now.clone();
    allowed.set_host_only("counter", false).unwrap();
    assert!(allowed.admits_viewer(&key(4)) && !allowed.holds_back(&key(4)));

    // A release that knows nothing of it signs the list without the key,
    // while another admin device changes something else.
    let mut without = now.clone();
    without.members.iter_mut().for_each(|m| m.host_only = None);
    assert!(!without.admits_viewer(&key(4)));
    assert!(without.set_host_only("counter", false).is_err());
    let merged = super::merge::merged(&[&without, &held]);
    assert!(!merged.admits_viewer(&key(4)));

    // Removed, neither key comes back.
    let mut removed = now;
    removed.remove("counter");
    assert!(removed.is_removed(&key(3)) && removed.is_removed(&key(4)));
    assert!(!removed.holds_back(&key(4)));
}

/// A computer added as host only is so from its first list, whatever name
/// its key was in the fleet under.
#[test]
fn pairing_as_host_only_never_admits_its_key() {
    let mut roster = roster_with(1);
    roster
        .pair("shop", key(3), Some(key(2)), None, false, 0)
        .unwrap();
    // The key was the laptop's, a viewing device: it is this computer now.
    roster.pair_host_only("shop", Some(key(2))).unwrap();
    assert!(!roster.admits_viewer(&key(2)) && roster.holds_back(&key(2)));
    assert!(roster.member("laptop").is_none());
    assert_eq!(roster.member("shop").unwrap().host_only, Some(key(2)));
    // A device that only views is not made one.
    roster.admit("tablet", key(5), false, 0).unwrap();
    assert!(roster.set_host_only("tablet", true).is_err());
}
