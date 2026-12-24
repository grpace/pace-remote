//! Two admin devices changing the fleet at the same moment.
//!
//! Every device a person carries is an admin device by default, and each
//! signs while the others may be asleep or out of reach. So a roster says
//! what it has seen: its **clock**, the newest version each admin device
//! signed that this roster was made from. One roster follows another only
//! when its clock covers the other's. When neither does, the two were
//! signed apart, and a device keeps both and acts on them together
//! ([`merged`]) until an admin device signs one roster from them.
//!
//! What merging keeps:
//!
//! - A removal, always. A key either roster removed is removed.
//! - A member either roster added.
//! - For each field of a member, and for the groups as a whole, the value
//!   changed last, by the [`Stamps`] the signer wrote. Equal stamps are
//!   settled by comparing the values, so every device reaches the same
//!   answer from the same rosters.
//! - Host only and the viewing key it holds back are one field, changed
//!   together; signed at the same version, host only stands.
//! - Two different machines given one name each keep their keys, and the
//!   later takes a number after the name.
//! - A computer whose key was replaced (`pace rekey`) is the same computer
//!   under its new key: what the other roster changed about it stays, and
//!   a removal of it in the other roster removes the new key too.

use super::{KeyChange, Member, Roster};
use crate::identity::Fingerprint;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt::Debug};

/// The newest version each admin device signed, by `author`.
pub type Clock = BTreeMap<String, u64>;

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The roster version that last changed each field of a member.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamps {
    #[serde(default, skip_serializing_if = "is_zero")]
    pub name: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub host: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub viewer: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub address: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tailnet: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub admin: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub key_offer: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub door: u64,
}

impl Stamps {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn all(at: u64) -> Self {
        Self {
            name: at,
            host: at,
            viewer: at,
            address: at,
            tailnet: at,
            admin: at,
            key_offer: at,
            door: at,
        }
    }

    /// `was`'s stamps, with `at` on each field `now` has changed.
    fn after(was: &Member, now: &Member, at: u64) -> Self {
        let s = &was.stamps;
        let stamp = |changed: bool, old: u64| if changed { at } else { old };
        Self {
            name: stamp(was.name != now.name || was.label != now.label, s.name),
            host: stamp(was.host != now.host, s.host),
            viewer: stamp(
                was.viewer != now.viewer || was.host_only != now.host_only,
                s.viewer,
            ),
            address: stamp(was.address != now.address, s.address),
            tailnet: stamp(was.tailnet != now.tailnet, s.tailnet),
            admin: stamp(was.admin != now.admin, s.admin),
            key_offer: stamp(was.key_offer != now.key_offer, s.key_offer),
            door: stamp(was.door != now.door, s.door),
        }
    }
}

/// How a clock names the admin device that signed: the start of its
/// viewing key. Nothing trusts it, every holder of the root key being
/// trusted alike; it only tells their changes apart.
fn author(key: &Fingerprint) -> String {
    hex::encode(&key.as_bytes()[..8])
}

/// `clock`, or for a roster signed without one, its version alone.
pub(crate) fn seen_of(clock: &Clock, version: u64) -> Clock {
    if clock.is_empty() {
        Clock::from([(String::new(), version)])
    } else {
        clock.clone()
    }
}

/// Whether a roster with clock `a` was made knowing everything `b` says.
pub(crate) fn covers(a: &Clock, b: &Clock) -> bool {
    b.iter()
        .all(|(who, version)| a.get(who).is_some_and(|held| held >= version))
}

impl Roster {
    /// What this roster has seen.
    pub(crate) fn seen(&self) -> Clock {
        seen_of(&self.clock, self.version)
    }

    /// Makes this, a changed copy of `before`, the next roster signed by
    /// the admin device with viewing key `by`: one version on, having seen
    /// all `before` has, with every changed field stamped. Call it after
    /// the change and before signing.
    pub fn advance(&mut self, before: &Roster, by: &Fingerprint) {
        let version = before.version + 1;
        self.version = version;
        let mut clock = before.seen();
        clock.insert(author(by), version);
        self.clock = clock;
        for member in &mut self.members {
            let was = before
                .members
                .iter()
                .find(|m| m.keys().iter().any(|k| member.keys().contains(k)))
                .or_else(|| before.member(&member.name));
            member.stamps = match was {
                Some(was) => Stamps::after(was, member, version),
                None => Stamps::all(version),
            };
        }
        self.groups_changed = if self.groups == before.groups {
            before.groups_changed
        } else {
            version
        };
    }
}

/// The value changed last; equal stamps are settled by the values
/// themselves, so both orders of merging give the same answer.
fn newer<T: Clone + Debug>(a: &T, at_a: u64, b: &T, at_b: u64) -> (T, u64) {
    if (at_b, format!("{b:?}")) > (at_a, format!("{a:?}")) {
        (b.clone(), at_b)
    } else {
        (a.clone(), at_a)
    }
}

/// One of a member's keys: a removed key never wins it.
fn key_slot(
    a: Option<Fingerprint>,
    at_a: u64,
    b: Option<Fingerprint>,
    at_b: u64,
    removed: &[Fingerprint],
) -> (Option<Fingerprint>, u64) {
    let alive = |k: Option<Fingerprint>| k.filter(|k| !removed.contains(k));
    match (alive(a), alive(b)) {
        (None, None) => (None, at_a.max(at_b)),
        (some, None) => (some, at_a),
        (None, some) => (some, at_b),
        (x, y) => newer(&x, at_a, &y, at_b),
    }
}

/// The key a member views with and whether it is held back (host only),
/// with the version that last changed them.
fn views_slot(
    a: &Member,
    b: &Member,
    removed: &[Fingerprint],
) -> (Option<Fingerprint>, Option<Fingerprint>, u64) {
    let (at_a, at_b) = (a.stamps.viewer, b.stamps.viewer);
    let key = |m: &Member| m.viewer.or(m.host_only);
    let (kept, at) = key_slot(key(a), at_a, key(b), at_b, removed);
    // A list signed by a release that knows no host-only computers has the
    // computer without any viewing key: host only all the same.
    let held_back = |m: &Member| m.is_host_only();
    let (held, at) = match (held_back(a), held_back(b)) {
        _ if at_a == at_b => (a.host_only.or(b.host_only).is_some(), at),
        (x, _) if at_a > at_b => (x, at.max(at_a)),
        (_, y) => (y, at.max(at_b)),
    };
    if held {
        (None, kept, at)
    } else {
        (kept, None, at)
    }
}

fn merge_member(a: &Member, b: &Member, removed: &[Fingerprint]) -> Member {
    let (sa, sb) = (&a.stamps, &b.stamps);
    // A name and what a person reads as it change together.
    let ((name, label), name_at) = newer(
        &(a.name.clone(), a.label.clone()),
        sa.name,
        &(b.name.clone(), b.label.clone()),
        sb.name,
    );
    let (host, host_at) = key_slot(a.host, sa.host, b.host, sb.host, removed);
    let (viewer, host_only, viewer_at) = views_slot(a, b, removed);
    let (address, address_at) = newer(&a.address, sa.address, &b.address, sb.address);
    let (tailnet, tailnet_at) = newer(&a.tailnet, sa.tailnet, &b.tailnet, sb.tailnet);
    let (admin, admin_at) = newer(&a.admin, sa.admin, &b.admin, sb.admin);
    let (key_offer, offer_at) = newer(&a.key_offer, sa.key_offer, &b.key_offer, sb.key_offer);
    let (door, door_at) = newer(&a.door, sa.door, &b.door, sb.door);
    Member {
        name,
        label,
        host,
        viewer,
        host_only,
        address,
        tailnet,
        // Made one apart from the list that made it host only.
        admin: admin && host_only.is_none(),
        key_offer: key_offer.filter(|_| host_only.is_none()),
        door,
        added: a.added.min(b.added),
        stamps: Stamps {
            name: name_at,
            host: host_at,
            viewer: viewer_at,
            address: address_at,
            tailnet: tailnet_at,
            admin: admin_at,
            key_offer: offer_at,
            door: door_at,
        },
    }
}

/// `name` with the first number after it that no name in `taken` has,
/// inside the 32 bytes a name may be.
fn numbered(name: &str, taken: &[String]) -> String {
    (2u32..)
        .map(|n| {
            let suffix = format!("-{n}");
            let keep = name.len().min(32 - suffix.len());
            format!("{}{suffix}", &name[..keep])
        })
        .find(|candidate| !taken.iter().any(|t| t.eq_ignore_ascii_case(candidate)))
        .expect("the numbers do not run out")
}

/// A key stays with one member, and a name with one member.
fn settle_members(members: &mut Vec<Member>, removed: &[Fingerprint]) {
    let mut keys = Vec::new();
    // The keys held back first: one that another member lists as a viewing
    // key is held back.
    for member in members.iter_mut() {
        if let Some(key) = member.host_only {
            if removed.contains(&key) || keys.contains(&key) {
                member.host_only = None;
            } else {
                keys.push(key);
            }
        }
    }
    for member in members.iter_mut() {
        for slot in [&mut member.host, &mut member.viewer] {
            if let Some(key) = *slot {
                if removed.contains(&key) || keys.contains(&key) {
                    *slot = None;
                } else {
                    keys.push(key);
                }
            }
        }
    }
    members.retain(|m| !m.keys().is_empty());
    let mut names: Vec<String> = Vec::new();
    for member in members.iter_mut() {
        if names.iter().any(|n| n.eq_ignore_ascii_case(&member.name)) {
            member.name = numbered(&member.name, &names);
        }
        names.push(member.name.clone());
    }
}

/// The key `key` became, through every replacement either roster states.
fn carried(key: Fingerprint, changes: &[KeyChange]) -> Fingerprint {
    let mut now = key;
    // A chain cannot be longer than the list; a loop in it stops here.
    for _ in 0..changes.len() {
        match changes.iter().find(|c| c.old == now) {
            Some(change) => now = change.new,
            None => break,
        }
    }
    now
}

/// Every key removed once replacements are followed: a key a roster took
/// out, and not by replacing it, takes the keys it was replaced by with it.
fn removed_with_successors(a: &Roster, b: &Roster, changes: &[KeyChange]) -> Vec<Fingerprint> {
    let mut removed = a.removed.clone();
    for key in &b.removed {
        if !removed.contains(key) {
            removed.push(*key);
        }
    }
    let outright = |r: &Roster| -> Vec<Fingerprint> {
        r.removed
            .iter()
            .filter(|k| !r.rekeyed.iter().any(|c| c.old == **k))
            .copied()
            .collect()
    };
    let mut gone = outright(a);
    gone.extend(outright(b));
    let mut followed = Vec::new();
    while let Some(key) = gone.pop() {
        if followed.contains(&key) {
            continue;
        }
        followed.push(key);
        for change in changes.iter().filter(|c| c.old == key) {
            if !removed.contains(&change.new) {
                removed.push(change.new);
            }
            gone.push(change.new);
        }
    }
    removed
}

fn merge_two(a: &Roster, b: &Roster) -> Roster {
    let mut out = a.clone();
    out.version = a.version.max(b.version);
    let mut clock = a.seen();
    for (who, version) in b.seen() {
        let entry = clock.entry(who).or_insert(0);
        *entry = (*entry).max(version);
    }
    out.clock = clock;
    for change in &b.rekeyed {
        if !out.rekeyed.contains(change) {
            out.rekeyed.push(change.clone());
        }
    }
    let changes = out.rekeyed.clone();
    out.removed = removed_with_successors(a, b, &changes);
    for statement in &b.removals {
        if !out
            .removals
            .iter()
            .any(|held| held.statement == statement.statement)
        {
            out.removals.push(statement.clone());
        }
    }
    // Both chains were checked to start alike, so the longer holds all of
    // the other's.
    if b.succession.len() > out.succession.len() {
        out.succession = b.succession.clone();
    }
    let (groups, groups_changed) = newer(&a.groups, a.groups_changed, &b.groups, b.groups_changed);
    out.groups = groups;
    out.groups_changed = groups_changed;
    // A list from before a computer's new key still means that computer.
    for group in &mut out.groups {
        for key in &mut group.computers {
            *key = carried(*key, &changes);
        }
    }

    let removed = out.removed.clone();
    // Each computer under the key it has now, on both sides.
    let current = |m: &Member| {
        let mut m = m.clone();
        m.host = m.host.map(|k| carried(k, &changes));
        m
    };
    let live = |m: &Member| m.keys().iter().any(|k| !removed.contains(k));
    let ours: Vec<Member> = a.members.iter().map(current).filter(live).collect();
    let mut others: Vec<Member> = b.members.iter().map(current).filter(live).collect();
    let mut members = Vec::new();
    for member in &ours {
        let same = others.iter().position(|other| {
            other
                .keys()
                .iter()
                .any(|k| !removed.contains(k) && member.keys().contains(k))
        });
        members.push(match same {
            Some(at) => merge_member(member, &others.remove(at), &removed),
            None => member.clone(),
        });
    }
    members.extend(others);
    settle_members(&mut members, &removed);
    out.members = members;
    out.tidy_groups(None);
    out
}

/// What several rosters signed apart say together, for rosters in an order
/// every device agrees on. A device acts on this while it holds them, and
/// an admin device signs it as the next roster.
pub(crate) fn merged(rosters: &[&Roster]) -> Roster {
    let (first, rest) = rosters.split_first().expect("at least one roster");
    rest.iter()
        .fold((*first).clone(), |held, next| merge_two(&held, next))
}
