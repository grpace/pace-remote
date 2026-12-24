//! Keeps `docs/protocol.md` describing the fleet's signed documents: the
//! roster and its members, removal statements, successions, and the
//! envelopes they are signed in. Each object's keys must be
//! named together in one place of the document (a table of fields, one
//! table cell, or one paragraph). Run with the rest (`cargo test`), and by
//! `scripts/ci.sh`'s Docs step. `pace-protocol`'s `tests/docs.rs` does the
//! same for the messages, and holds the reading of the document both use.
//!
//! Each sample is a struct literal, which does not compile until a new
//! field is given a value; give a new optional field one, or it is left
//! out of the JSON and not checked. What this cannot catch: a field's
//! type, optionality or meaning.

#[path = "../../pace-protocol/tests/doc_model/mod.rs"]
mod doc_model;

use pace_network::{
    Fingerprint,
    fleet::{Group, Member, RemovalStatement, RootKey, Roster},
    recovery::{RecoveryCode, Succession},
};
use serde_json::Value;
use std::collections::BTreeSet;

#[test]
fn docs_protocol_names_every_field_of_the_fleets_documents() {
    let key = Fingerprint::from_bytes([0x22; 32]);
    let root = RootKey::generate().unwrap();
    let roster = Roster {
        fleet: root.public().fleet_id(),
        root: root.public().to_base64(),
        version: 1,
        clock: [("0011223344556677".to_owned(), 1)].into(),
        groups_changed: 1,
        rekeyed: vec![pace_network::fleet::KeyChange { old: key, new: key }],
        members: vec![Member {
            name: "desk".into(),
            label: Some("Desk".into()),
            host: Some(key),
            viewer: Some(key),
            host_only: None,
            address: Some("desk:47600".into()),
            tailnet: Some("100.64.0.1".parse().unwrap()),
            admin: true,
            key_offer: Some("100.64.0.2:47602".parse().unwrap()),
            door: Some("100.64.0.2:47604".parse().unwrap()),
            added: 1,
            stamps: pace_network::fleet::Stamps {
                name: 1,
                host: 1,
                viewer: 1,
                address: 1,
                tailnet: 1,
                admin: 1,
                key_offer: 1,
                door: 1,
            },
        }],
        removed: vec![key],
        removals: Vec::new(),
        succession: Vec::new(),
        groups: vec![Group {
            name: "Lab".into(),
            computers: vec![key],
        }],
        removing: Vec::new(),
    };
    let recovery = RecoveryCode::from_secret([7; 18]).key();
    let succession = recovery
        .succeed(1, &root.public(), &recovery.public(), 1)
        .set_by(&root)
        .unwrap();
    let statement = RemovalStatement {
        fleet: root.public().fleet_id(),
        keys: vec![key],
        version: 1,
        replaced: true,
        clock: [("0011223344556677".to_owned(), 1)].into(),
    };
    let removal = root.sign_removal(&statement).unwrap();
    let mut roster = roster;
    roster.removals = vec![removal.clone()];
    roster.succession = vec![succession.clone()];
    let mut objects: Vec<(&str, BTreeSet<String>)> = Vec::new();
    let mut add = |what: &'static str, value: Value| {
        if let Value::Object(map) = &value {
            objects.push((what, map.keys().cloned().collect()));
        }
        let mut nested = Vec::new();
        doc_model::nested_objects(&value, &[], &mut nested);
        objects.extend(nested.into_iter().map(|keys| (what, keys)));
    };
    add("the roster", serde_json::to_value(&roster).unwrap());
    add(
        "a removal statement",
        serde_json::to_value(&statement).unwrap(),
    );
    add(
        "a removal statement's envelope",
        serde_json::from_str(&removal.to_text()).unwrap(),
    );
    add(
        "the roster's envelope",
        serde_json::from_str(&root.sign(&roster).unwrap()).unwrap(),
    );
    add(
        "a succession",
        serde_json::to_value(serde_json::from_str::<Succession>(&succession.statement).unwrap())
            .unwrap(),
    );
    add(
        "a succession's envelope",
        serde_json::to_value(&succession).unwrap(),
    );

    let doc = doc_model::read();
    let problems: Vec<String> = objects
        .iter()
        .filter(|(_, keys)| !doc.names_together(keys))
        .map(|(what, keys)| {
            let named: BTreeSet<&String> = doc.places.iter().flat_map(|p| &p.names).collect();
            let never: Vec<_> = keys.iter().filter(|k| !named.contains(k)).collect();
            format!("{what}: no one table, cell or paragraph names all of {keys:?} (never named at all: {never:?})")
        })
        .collect();
    assert!(
        problems.is_empty(),
        "docs/protocol.md no longer describes what the code writes. Name each field in the \
         table of the document it belongs to (section 10):\n  {}",
        problems.join("\n  ")
    );
}
