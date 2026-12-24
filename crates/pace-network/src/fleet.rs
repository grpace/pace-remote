//! The fleet: one identity all of a person's machines share.
//!
//! A fleet has a root signing key (P-256), created on the first device and
//! held only by admins. The root key signs the **roster**: every member's
//! device keys, the keys that were removed, and a version that only goes
//! up. Hosts admit viewers the roster lists, viewers trust hosts the
//! roster lists, and a machine accepts a new roster only when the root key
//! it already holds signed it and its version is newer than its own.
//!
//! On disk a fleet is a directory both the host and the viewer of a
//! machine read (see [`FleetDir`]):
//!
//! | File | What |
//! |---|---|
//! | `root.pub` | The root public key: the trust anchor, written once |
//! | `roster.json` | The signed roster, exactly as signed |
//! | `root-key.json` | On admin devices only: where the root private key is kept ([`crate::keystore`]). `root-key.pem`, the key itself readable by its owner only, where the system has no store for it |
//! | `removals.json` | When this device learned of each removal, and the name the key had |
//! | `removed.json` | The root key's statements that this device's keys were removed |
//! | `rivals.json` | Rosters signed apart from `roster.json` by another admin device, held until one roster is signed from them (`merge`) |
//!
//! The root key can be replaced, by the fleet's recovery code and by
//! nothing else ([`crate::recovery`]): the roster carries the chain of
//! statements that did it, and a device follows it to the new key.

mod merge;

pub use merge::{Clock, Stamps};

use crate::identity::Fingerprint;
use crate::keystore::KeyUse;
use crate::recovery::{RecoveryPublic, SignedSuccession};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{
    rand::SystemRandom,
    signature::{
        ECDSA_P256_SHA256_FIXED, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair,
        UnparsedPublicKey,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fmt, fs, io,
    net::IpAddr,
    path::{Path, PathBuf},
};

mod dir;
mod keys;
mod roster;
mod watched;

pub use dir::*;
pub use keys::*;
pub use roster::*;
pub use watched::{LOOK_EVERY, Watched};

/// Why a roster, a key or the fleet's folder could not be used.
#[derive(Debug, thiserror::Error)]
pub enum FleetError {
    #[error("cannot read or write {path}: {source}")]
    Io { path: String, source: io::Error },
    #[error("the roster is not signed by this fleet's root key")]
    BadSignature,
    #[error("the fleet's list belongs to another fleet ({0})")]
    OtherFleet(String),
    #[error("list version {offered} isn't newer than version {held}, which this device has")]
    NotNewer { offered: u64, held: u64 },
    #[error("malformed fleet data: {0}")]
    Malformed(String),
    #[error("this device is already in fleet {0}")]
    AlreadyInFleet(String),
    #[error("the fleet key doesn't belong to this fleet")]
    WrongRootKey,
    #[error(transparent)]
    Key(#[from] crate::keystore::KeyError),
    #[error(
        "it was signed with a fleet key this fleet has replaced: the fleet's recovery code named \
         a new one, and nothing the old key signs counts anymore"
    )]
    Superseded,
    #[error(
        "it carries another recovery code's chain than the one this device holds for the fleet. \
         Only a recovery code can name a new fleet key or a new code, so either a second admin \
         device made a code of its own, or whoever holds a fleet key taken from one reached this \
         device first. This device has to join the fleet again: on it, `pace leave`, then `pace \
         join`"
    )]
    OtherRecovery,
    #[error("a name is 1 to 32 letters, digits, '.', '-' or '_'")]
    BadName,
    #[error("the fleet's list doesn't remove this device")]
    DoesNotRemove,
    /// Something another machine wrote was refused, and why.
    #[error("{0}")]
    Refused(String),
    #[error(
        "this is a key that was removed from the fleet ({0}); a removed key stays removed. The \
         machine must join with a new one: on it, Leave the Fleet (`pace leave`), then Join a Fleet \
         (`pace join`)"
    )]
    KeyRemoved(Fingerprint),
    /// A change to the fleet's groups that cannot be made, in words.
    #[error("{0}")]
    Group(String),
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

fn malformed(e: impl fmt::Display) -> FleetError {
    FleetError::Malformed(e.to_string())
}

/// Whether `name` can name a member: short, and safe to show and type.
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The fleet a device belongs to: its trust anchor and current roster.
#[derive(Debug, Clone)]
pub struct Fleet {
    pub root: RootPublic,
    /// What the fleet says now: the roster held or, while it holds rosters
    /// two admin devices signed apart, what they say together (`merge`).
    pub roster: Roster,
    /// The newest roster held, exactly as signed, to pass on.
    pub signed: String,
    /// The rosters held that were signed apart from `signed`, exactly as
    /// signed. Passed on with it until an admin device signs one roster
    /// from them all.
    pub rivals: Vec<String>,
}

/// A signed roster this device holds, with what it says.
struct Head {
    signed: String,
    body: String,
    roster: Roster,
}

impl Head {
    fn new(signed: String, roster: Roster) -> Result<Self, FleetError> {
        let body = serde_json::from_str::<Envelope>(&signed)
            .map_err(malformed)?
            .roster;
        Ok(Self {
            signed,
            body,
            roster,
        })
    }

    /// Whether this was signed knowing every change `other` was made
    /// from, by its clock. Two rosters with one clock and different words
    /// were signed apart (a device restored from a backup signing again).
    fn follows(&self, other: &Head) -> bool {
        let (mine, theirs) = (self.roster.seen(), other.roster.seen());
        merge::covers(&mine, &theirs) && (mine != theirs || self.body == other.body)
    }

    /// Whether this was made knowing everything `other` says, so that
    /// `other` can be let go of for it: it follows it, and carries all of
    /// its chain of successions. The clock is the root key's word and the
    /// chain is the recovery key's ([`crate::recovery`]), so no clock
    /// makes up for a missing part of the chain. A roster that follows
    /// another by its clock and has less of the chain was not made from
    /// it, whatever the clock says (an admin device restored from an old
    /// backup signs like that, and so does whoever holds a copy of the
    /// root key and not the recovery code): the two count as signed
    /// apart, and the one with the chain is never let go of for the other.
    fn covers(&self, other: &Head) -> bool {
        self.follows(other)
            && crate::recovery::begins_with(&self.roster.succession, &other.roster.succession)
    }
}

/// Most rosters signed apart that a device holds at once. Only a holder of
/// the root key can make one, and a person's devices make a few at most.
const MAX_HEADS: usize = 16;

/// The chain of successions rosters held together carry: the longest, as
/// their merge takes it (`merge`).
fn chain_of(heads: &[Head]) -> &[SignedSuccession] {
    heads.iter().fold(&[], |longest, head| {
        if head.roster.succession.len() > longest.len() {
            &head.roster.succession
        } else {
            longest
        }
    })
}

/// The rosters that still count, newest first in an order every device
/// agrees on: none that another was made from. Of more than a device
/// holds the newest stay, and with them the one that carries the chain of
/// successions, however old: the chain is held nowhere else, and letting
/// that roster go would be letting the recovery code go.
fn settle_heads(mut heads: Vec<Head>) -> Vec<Head> {
    heads.sort_by(|a, b| {
        b.roster
            .version
            .cmp(&a.roster.version)
            .then_with(|| b.body.cmp(&a.body))
    });
    heads.dedup_by(|a, b| a.body == b.body);
    let stale: Vec<bool> = heads
        .iter()
        .enumerate()
        .map(|(i, head)| {
            heads
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && other.covers(head))
        })
        .collect();
    let mut stale = stale.into_iter();
    heads.retain(|_| !stale.next().unwrap_or(false));
    if heads.len() > MAX_HEADS {
        let chain = chain_of(&heads).len();
        let carrier = heads
            .iter()
            .position(|head| head.roster.succession.len() == chain);
        if let Some(at) = carrier.filter(|at| *at >= MAX_HEADS) {
            heads.swap(MAX_HEADS - 1, at);
        }
        heads.truncate(MAX_HEADS);
    }
    heads
}

impl Fleet {
    /// The fleet's ID, from its root key (`RootPublic::fleet_id`).
    pub fn id(&self) -> String {
        self.root.fleet_id()
    }

    /// The fleet and roster version this device holds, for the exchange.
    pub fn state(&self) -> pace_protocol::control::FleetState {
        pace_protocol::control::FleetState {
            id: self.id(),
            roster_version: self.roster.version,
            digest: self.digest(),
        }
    }

    /// Every roster held, exactly as signed: the newest, then its rivals.
    pub fn documents(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.signed.as_str()).chain(self.rivals.iter().map(String::as_str))
    }

    /// Names what this device holds, whichever order it came in: two
    /// devices with one digest have nothing to give each other.
    pub fn digest(&self) -> String {
        let mut documents: Vec<&str> = self.documents().collect();
        documents.sort_unstable();
        let mut hash = Sha256::new();
        for document in documents {
            hash.update(document.as_bytes());
            hash.update([0]);
        }
        hex::encode(&hash.finalize()[..16])
    }

    fn heads(&self) -> Vec<Head> {
        self.documents()
            .filter_map(|text| {
                let roster = claimed_roster(text).ok()?;
                Head::new(text.to_owned(), roster).ok()
            })
            .collect()
    }

    /// Checks a roster offered by a peer: signed by this fleet's root, and
    /// not one this device holds or holds a later roster of.
    pub fn check_newer(&self, signed: &str) -> Result<Roster, FleetError> {
        Ok(self.check_offer(signed)?.roster)
    }

    /// Checks a roster offered by a peer, and says which root key it
    /// leaves this device with. Its chain of successions must begin with
    /// the one held ([`crate::recovery::follow`]); it must be signed by
    /// the root key that chain ends at; and nothing held here may have
    /// been made from it, unless the chain named another root key:
    /// everything the replaced key signed is behind anything its successor
    /// signs, whatever version it claimed. A roster signed apart from the
    /// one held is taken beside it ([`FleetDir::adopt`]), whatever its
    /// version: that is how neither admin device's change is lost.
    ///
    /// One chain may be shorter than the one held and still count: a
    /// roster signed under this same root key by an admin device that had
    /// not yet heard the fleet got its recovery code, or its newest. Under
    /// any other key a shorter chain is a roster from before a replaced
    /// key. Such a roster is only ever taken beside the one that carries
    /// the chain, never in its place, whatever its clock and its version
    /// say (`Head::covers`, [`FleetDir::adopt`]): the root key would
    /// otherwise undo, with one roster, what only the recovery key may
    /// change. And a roster with more of the chain than those held is
    /// news whatever its clock says, for the same reason.
    ///
    /// Whatever chain a roster carries must also hold together on its own
    /// ([`crate::recovery::consistent`]), though this device has checked
    /// its beginning before: the roster is passed on, and a device that
    /// has pinned nothing yet checks every link. A copy of the chain it
    /// could not check would leave it, and whoever joins later, unable to
    /// follow the recovery code.
    pub fn check_offer(&self, signed: &str) -> Result<Offer, FleetError> {
        let claimed = claimed_roster(signed)?;
        crate::recovery::consistent(&claimed.succession)?;
        let held = &self.roster.succession;
        let followed = if claimed.succession.len() < held.len()
            && crate::recovery::begins_with(held, &claimed.succession)
        {
            if self.root.verify(signed).is_err() {
                return Err(FleetError::Superseded);
            }
            crate::recovery::Followed {
                root: self.root.clone(),
                rotated: false,
            }
        } else {
            crate::recovery::follow(&self.root, held, &claimed.succession)?
        };
        let roster = followed.root.verify(signed)?;
        if !followed.rotated {
            let offered = Head::new(signed.to_owned(), roster.clone())?;
            if self.heads().iter().any(|head| head.covers(&offered)) {
                return Err(FleetError::NotNewer {
                    offered: roster.version,
                    held: self.roster.version,
                });
            }
        }
        Ok(Offer {
            roster,
            root: followed.root,
            rotated: followed.rotated,
        })
    }

    /// Whether `id` is one this fleet had under a root key since replaced:
    /// a peer naming it holds a roster from before, and is offered this
    /// one.
    pub fn is_ancestor(&self, id: &str) -> bool {
        self.roster.ancestors().iter().any(|a| a == id)
    }

    /// Whether a peer that named `theirs` may lack something this device
    /// holds: the same fleet with an older roster or different rosters (it
    /// may hold one signed apart from this device's, and both are passed
    /// on), or the fleet under a replaced root key.
    pub fn ahead_of(&self, theirs: &pace_protocol::control::FleetState) -> bool {
        if self.is_ancestor(&theirs.id) {
            return true;
        }
        theirs.id == self.id()
            && (theirs.roster_version < self.roster.version
                || (!theirs.digest.is_empty() && theirs.digest != self.digest()))
    }

    /// Checks a host's statement that this device's key `own` was removed
    /// (`Control::Removed`): signed by the root key this device holds, for
    /// this fleet and this very key, and not contradicted by a newer
    /// roster held here that still lists the key. A removed key stays
    /// removed, so a statement stays true; the version check only keeps a
    /// statement from before a roster this device trusts from overruling
    /// it.
    pub fn removal_statement(
        &self,
        signed: &SignedRemoval,
        own: &Fingerprint,
    ) -> Result<RemovalStatement, FleetError> {
        self.removal_checked(signed, own).map(|(st, _)| st)
    }

    /// [`Self::removal_statement`], and whether it came from a take-over:
    /// a statement signed by another root key than the one held is
    /// believed only through the chain of successions it carries, which
    /// must begin with the chain held here and go on, link by link, signed
    /// by the recovery key before ([`crate::recovery::follow`], the rule
    /// for rosters), to the key that signed it. Only the recovery code
    /// extends a chain this device has pinned, so without the code nobody
    /// can make this device believe a take-over left it out. (A device
    /// that has pinned no chain takes a first link only with the
    /// signature of the root key it holds, which could state a removal
    /// directly anyway.)
    ///
    /// The key that signed need not be the last on the chain: any root
    /// key the chain passes through after the one held here will do. A
    /// device that replaces the root key states the removals of that step
    /// under the key it is replacing, the one a machine a step behind can
    /// check alone; a machine two steps behind holds neither that key nor
    /// the newest, and reaches the one that signed by the same links. A
    /// key on the way was the fleet's own, named by the code, and a
    /// machine that is behind already takes a roster such a key signed.
    pub fn removal_checked(
        &self,
        signed: &SignedRemoval,
        own: &Fingerprint,
    ) -> Result<(RemovalStatement, Option<TakenOver>), FleetError> {
        let (statement, taken_over) = match signed.verify(&self.root) {
            Ok(statement) => (statement, None),
            Err(e) if signed.succession.is_empty() => return Err(e),
            Err(_) => {
                let followed = crate::recovery::follow(
                    &self.root,
                    &self.roster.succession,
                    &signed.succession,
                )?;
                if !followed.rotated {
                    return Err(FleetError::BadSignature);
                }
                // The whole chain holds. Which of the keys on it, after
                // the one held here, signed: the newest first.
                let held = self.roster.succession.len();
                let statement = (held + 1..=signed.succession.len())
                    .rev()
                    .find_map(|upto| {
                        let on_the_way = crate::recovery::follow(
                            &self.root,
                            &self.roster.succession,
                            &signed.succession[..upto],
                        )
                        .ok()?;
                        signed.verify(&on_the_way.root).ok()
                    })
                    .ok_or(FleetError::BadSignature)?;
                let last = signed
                    .succession
                    .last()
                    .ok_or(FleetError::BadSignature)?
                    .claimed()?;
                // Whether the code the person has still takes the fleet
                // back: it does unless the chain made another. A machine
                // whose roster is from before the fleet had a code pins
                // none, and that was read as "a new code was made", which
                // told the owner a code that works to start a new fleet
                // instead. Such a machine goes by the chain it was just
                // shown: one code from its first link to its last is the
                // only code the fleet ever had.
                let known = match self.roster.recovery() {
                    Some(held) => Some(held.to_base64()),
                    None => signed
                        .succession
                        .first()
                        .and_then(|first| first.claimed().ok())
                        .map(|first| first.recovery),
                };
                let new_code = known.as_deref() != Some(last.recovery.as_str());
                (
                    statement,
                    Some(TakenOver {
                        fleet: followed.root.fleet_id(),
                        new_code,
                        time: last.time,
                    }),
                )
            }
        };
        if !statement.keys.contains(own) {
            return Err(FleetError::DoesNotRemove);
        }
        // Older only if the roster held was made from the one that removed
        // the key: one signed apart from it says nothing against it.
        let stated = merge::seen_of(&statement.clock, statement.version);
        let held = self.roster.seen();
        if held != stated && merge::covers(&held, &stated) && !self.roster.is_removed(own) {
            return Err(FleetError::NotNewer {
                offered: statement.version,
                held: self.roster.version,
            });
        }
        Ok((statement, taken_over))
    }

    /// The root key's statement that `key` was removed, as given to the
    /// machine holding it, whose hello named the fleet `their_id`: as kept,
    /// when that is this fleet's ID; with the fleet's chain of successions,
    /// when it is an ID this fleet had under a root key since replaced, so
    /// the machine can check it against the key it holds
    /// ([`Self::removal_checked`]). `None` for any other ID, or a removal
    /// with no statement yet.
    pub fn statement_for(&self, key: &Fingerprint, their_id: &str) -> Option<SignedRemoval> {
        let mut statement = self.roster.removal_for(key)?.clone();
        if their_id != self.id() {
            if !self.is_ancestor(their_id) {
                return None;
            }
            statement.succession = self.roster.succession.clone();
        }
        Some(statement)
    }

    /// Whether the machine with viewing key `viewer` and host key `host` is
    /// a host-only computer of this fleet: opened by the others, and
    /// opening none.
    pub fn host_only(&self, viewer: Option<Fingerprint>, host: Option<Fingerprint>) -> bool {
        let roster = &self.roster;
        !viewer.is_some_and(|key| roster.admits_viewer(&key))
            && viewer
                .into_iter()
                .chain(host)
                .filter(|key| !roster.is_removed(key))
                .filter_map(|key| roster.member_holding(&key))
                .any(Member::is_host_only)
    }

    /// Where the machine holding `keys` (its viewing key, and its host key
    /// if it has one) stands in this roster. A key a member lists, and the
    /// removed list does not, makes it a member, whatever happened to its
    /// other key; a key on the removed list, with none listed, makes it
    /// removed.
    pub fn standing(&self, keys: &[Fingerprint]) -> Standing {
        let roster = &self.roster;
        let listed = keys
            .iter()
            .filter(|k| !roster.is_removed(k))
            .find_map(|k| roster.member_holding(k));
        if let Some(member) = listed {
            return Standing::Member(member.name.clone());
        }
        if keys.iter().any(|k| roster.is_removed(k)) {
            return Standing::Removed(Removal {
                fleet: self.id(),
                name: None,
                replaced: false,
                version: roster.version,
                learned: None,
                taken_over: None,
            });
        }
        Standing::NotListed
    }
}

/// A roster a device may take ([`Fleet::check_offer`]).
#[derive(Debug, Clone)]
pub struct Offer {
    pub roster: Roster,
    /// The root key it leaves the device with.
    pub root: RootPublic,
    /// Whether that is another key than the one held.
    pub rotated: bool,
}

/// Where a machine stands in the fleet it holds, by its own keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// A member lists one of its keys: by this name.
    Member(String),
    /// Its keys are on the removed list, and no member lists any of them:
    /// they no longer open or share anything in this fleet.
    Removed(Removal),
    /// The roster says nothing of its keys.
    NotListed,
}

/// What this machine knows of its own removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removal {
    /// The fleet's id.
    pub fleet: String,
    /// The name it had, when this machine took the roster that removed
    /// it (`removals.json`); `None` when it did not record it.
    pub name: Option<String>,
    /// Another member has that name now, with other keys: it was replaced.
    pub replaced: bool,
    /// The roster version that removed it, or the one held when that was
    /// not recorded.
    pub version: u64,
    /// When this machine learned of it, in seconds since the Unix epoch:
    /// when it took that roster, or else when its roster was last written.
    pub learned: Option<u64>,
    /// It was left out when the fleet was taken over with its recovery
    /// code, which this machine checked ([`Fleet::removal_checked`]).
    pub taken_over: Option<TakenOver>,
}

/// A fleet taken over with its recovery code, as a machine it left out
/// knows it: the new root key's statement of its removal, believed through
/// the chain from the root key it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenOver {
    /// The fleet's ID under the new root key.
    pub fleet: String,
    /// The same step made a new recovery code: the one this machine's
    /// fleet had no longer takes the fleet back.
    pub new_code: bool,
    /// When the code named the new root key, in Unix seconds, as signed.
    pub time: u64,
}

impl Removal {
    /// What happened, in words: "studio was replaced in fleet f580…1ae5
    /// by another machine of that name (roster version 7), learned
    /// 2026-11-19 14:02 UTC".
    pub fn words(&self) -> String {
        let who = self.name.as_deref().unwrap_or("this device");
        let what = if self.taken_over.is_some() {
            format!(
                "{who} was left out of fleet {} when it was taken over with its recovery code",
                self.fleet
            )
        } else if self.replaced {
            format!(
                "{who} was replaced in fleet {} by another device of that name",
                self.fleet
            )
        } else {
            format!("{who} was removed from fleet {}", self.fleet)
        };
        match self.learned {
            Some(at) => format!(
                "{what} (list version {}), learned {}",
                self.version,
                crate::date_time(at)
            ),
            None => format!("{what} (list version {})", self.version),
        }
    }
}

#[cfg(test)]
mod tests;
