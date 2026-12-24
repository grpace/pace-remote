//! The roster: who is in the fleet, as what, and the groups a person named.

use super::*;

/// One machine in the fleet. A machine that runs both a host and a viewer
/// has a key for each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    /// Its name in the fleet: what its address, `ssh <name>` and the
    /// command line use ([`valid_name`]).
    pub name: String,
    /// What a person called it, as they typed it ("Mom's iPhone"), shown
    /// wherever a person reads its name; `None` when that is its name
    /// ([`Member::shown`]). Changed with `name`, and merged with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The key its host (`pace-host`) shows, if it is a host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<Fingerprint>,
    /// The key it views with (`pace-viewer`, `pace`), if it views.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer: Option<Fingerprint>,
    /// The key a host-only computer would view with. An admin device chose
    /// that it is opened and never opens another ([`Roster::set_host_only`]),
    /// so its key is kept here and not in `viewer`: no computer admits it,
    /// one that has never heard of this field included, and an admin device
    /// can put it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_only: Option<Fingerprint>,
    /// Where its host is reached, as the admin named it: a tailnet name or
    /// address and port.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Its tailnet address, as the admin saw it: its own when it made the
    /// fleet, a caller's that Tailscale vouched for when it joined with
    /// its code. Only for finding the device in Tailscale's list, so a
    /// device whose name in the fleet differs from its Tailscale name is
    /// still found; nothing trusts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet: Option<IpAddr>,
    /// Whether it was given the root key. For people, and for the device
    /// itself: one this says is not an admin device lets go of a copy it
    /// holds (`pace_cli::settle_root_key`). Nothing trusts it.
    #[serde(default)]
    pub admin: bool,
    /// Where an admin device is offering this member the fleet's root key,
    /// while it waits for the member to take it (`crate::handover`): a hint
    /// for finding that admin device, nothing more. Whoever answers there
    /// must still prove a key this roster names as an admin device's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_offer: Option<std::net::SocketAddr>,
    /// On an admin device: where it gives the fleet's roster to the fleet's
    /// devices while one of its programs runs ([`crate::door`]), for a
    /// device that knows of no computer to ask. A hint: what it gives is
    /// checked like any roster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub door: Option<std::net::SocketAddr>,
    /// When it joined, in seconds since the Unix epoch.
    pub added: u64,
    /// Which roster version last changed each field, for merging rosters
    /// two admin devices signed apart (`merge`).
    #[serde(default, skip_serializing_if = "Stamps::is_empty")]
    pub stamps: Stamps,
}

impl Member {
    /// The name a person reads: what they typed, else its name.
    pub fn shown(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.name)
    }

    /// Every key it holds: host and viewing, a host-only computer's
    /// included.
    pub fn keys(&self) -> Vec<Fingerprint> {
        [self.host, self.viewer, self.host_only]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Whether it is a computer the fleet opens that opens none itself.
    pub fn is_host_only(&self) -> bool {
        self.host.is_some() && self.viewer.is_none()
    }

    /// What it is, in a person's words: a computer the others open, or a
    /// device that opens them.
    pub fn kind(&self) -> &'static str {
        if self.host.is_some() {
            "computer"
        } else {
            "device"
        }
    }

    /// What it may do in the fleet, in a person's words, as `pace role`
    /// takes them.
    pub fn role(&self) -> &'static str {
        if self.is_host_only() {
            "host-only"
        } else if self.admin {
            "admin"
        } else {
            "standard"
        }
    }
}

/// The signed list of who is in the fleet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roster {
    /// The fleet's ID, as [`RootPublic::fleet_id`] gives it.
    pub fleet: String,
    /// The root public key, base64. Set when signed.
    pub root: String,
    /// Only goes up: each roster is numbered past every roster it was made
    /// from. Which roster follows which is said by `clock`.
    pub version: u64,
    /// The newest version each admin device signed that this roster was
    /// made from (`merge`). Empty on a fleet's first roster.
    #[serde(default, skip_serializing_if = "Clock::is_empty")]
    pub clock: Clock,
    pub members: Vec<Member>,
    /// Keys that were members once and are refused from now on, even if a
    /// member entry still listed them.
    #[serde(default)]
    pub removed: Vec<Fingerprint>,
    /// The root key's statement for each removed key ([`RemovalStatement`]),
    /// made when the roster that removed it was signed. A host gives a
    /// removed caller its own statement, and nothing else. A removed key
    /// without one gets it at the next signing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removals: Vec<SignedRemoval>,
    /// The chain of successions: the recovery key's statements of which
    /// root key is the fleet's, oldest first ([`crate::recovery`]). Empty
    /// for a fleet with no recovery code. A device takes a roster only if
    /// this begins with the chain it holds ([`crate::recovery::follow`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub succession: Vec<SignedSuccession>,
    /// The groups a person named (Home, Lab), each listing its computers by
    /// host key. A name for opening several at once and for finding them:
    /// a group admits nothing and trusts nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
    /// The roster version that last changed the groups (`merge`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub groups_changed: u64,
    /// Host keys replaced by the same computer (`pace rekey`): the old
    /// key is in `removed`, and this says it lives on as the new one, so
    /// merging can tell it from a key taken out (`merge`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rekeyed: Vec<KeyChange>,
    /// The keys of each member taken out since this roster was read, and
    /// whether another machine took its place: each group gets one
    /// statement when the roster is signed. Never stored or sent.
    #[serde(skip)]
    pub removing: Vec<(Vec<Fingerprint>, bool)>,
}

impl Roster {
    /// An empty roster, at version 0.
    pub fn new() -> Self {
        Self {
            fleet: String::new(),
            root: String::new(),
            version: 0,
            clock: Clock::new(),
            members: Vec::new(),
            removed: Vec::new(),
            removals: Vec::new(),
            succession: Vec::new(),
            groups: Vec::new(),
            groups_changed: 0,
            rekeyed: Vec::new(),
            removing: Vec::new(),
        }
    }

    /// The group called `name`, ignoring case.
    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(name.trim()))
    }

    /// The names of the groups `member` is in, as the roster orders them.
    pub fn groups_of(&self, member: &Member) -> Vec<String> {
        let Some(host) = member.host else {
            return Vec::new();
        };
        self.groups
            .iter()
            .filter(|g| g.computers.contains(&host))
            .map(|g| g.name.clone())
            .collect()
    }

    /// The computers of `group` the roster still lists, by name.
    pub fn in_group(&self, group: &Group) -> Vec<&Member> {
        let mut members: Vec<&Member> = self
            .members
            .iter()
            .filter(|m| {
                m.host
                    .is_some_and(|k| group.computers.contains(&k) && !self.is_removed(&k))
            })
            .collect();
        members.sort_by_key(|m| m.name.to_ascii_lowercase());
        members
    }

    /// Puts the computer called `computer` in the group `group`, making the
    /// group when there is none by that name, or takes it out. A group left
    /// with no computers is gone. Returns whether anything changed.
    pub fn set_in_group(
        &mut self,
        group: &str,
        computer: &str,
        inside: bool,
    ) -> Result<bool, FleetError> {
        let group = group.trim();
        let member = self
            .member(computer)
            .ok_or_else(|| FleetError::Group(format!("no device is called {computer}")))?;
        let host = member.host.ok_or_else(|| {
            FleetError::Group(format!(
                "{} is a device that opens computers: only a computer goes in a group",
                member.name
            ))
        })?;
        let at = self
            .groups
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(group));
        let changed = match (at, inside) {
            (Some(i), true) if self.groups[i].computers.contains(&host) => false,
            (Some(i), true) => {
                self.groups[i].computers.push(host);
                true
            }
            (None, true) => {
                if !valid_group_name(group) {
                    return Err(FleetError::Group(bad_group_name(group)));
                }
                self.groups.push(Group {
                    name: group.to_owned(),
                    computers: vec![host],
                });
                true
            }
            (Some(i), false) => {
                let before = self.groups[i].computers.len();
                self.groups[i].computers.retain(|k| *k != host);
                before != self.groups[i].computers.len()
            }
            (None, false) => false,
        };
        self.groups.retain(|g| !g.computers.is_empty());
        Ok(changed)
    }

    /// Gives the group `name` the name `to`.
    pub fn rename_group(&mut self, name: &str, to: &str) -> Result<(), FleetError> {
        let to = to.trim();
        if !valid_group_name(to) {
            return Err(FleetError::Group(bad_group_name(to)));
        }
        let at = self
            .groups
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| FleetError::Group(format!("no group is called {name}")))?;
        if self
            .groups
            .iter()
            .enumerate()
            .any(|(i, g)| i != at && g.name.eq_ignore_ascii_case(to))
        {
            return Err(FleetError::Group(format!("a group is called {to} already")));
        }
        self.groups[at].name = to.to_owned();
        Ok(())
    }

    /// Deletes the group `name`. Its computers stay in the fleet.
    pub fn delete_group(&mut self, name: &str) -> Option<Group> {
        let at = self
            .groups
            .iter()
            .position(|g| g.name.eq_ignore_ascii_case(name.trim()))?;
        Some(self.groups.remove(at))
    }

    /// Keeps the groups to the computers the roster lists: a host key
    /// replaced takes its place in them, a key no member holds leaves, and
    /// a group left empty is gone.
    pub(super) fn tidy_groups(&mut self, replaced: Option<(Fingerprint, Fingerprint)>) {
        let hosts: Vec<Fingerprint> = self.members.iter().filter_map(|m| m.host).collect();
        for group in &mut self.groups {
            if let Some((old, new)) = replaced {
                for key in &mut group.computers {
                    if *key == old {
                        *key = new;
                    }
                }
            }
            let mut seen = Vec::new();
            group.computers.retain(|k| {
                hosts.contains(k) && !seen.contains(k) && {
                    seen.push(*k);
                    true
                }
            });
        }
        self.groups.retain(|g| !g.computers.is_empty());
    }

    /// The fleet's recovery key, when it has a recovery code.
    pub fn recovery(&self) -> Option<RecoveryPublic> {
        crate::recovery::pinned(&self.succession)
    }

    /// When the root key was last replaced, and how many times: the
    /// successions that named another root key than the one before.
    pub fn replaced_root(&self) -> Option<(u64, usize)> {
        let said: Vec<_> = self
            .succession
            .iter()
            .filter_map(|s| s.claimed().ok())
            .collect();
        let changes: Vec<_> = said.windows(2).filter(|w| w[0].root != w[1].root).collect();
        changes.last().map(|w| (w[1].time, changes.len()))
    }

    /// The IDs this fleet had under root keys since replaced.
    pub fn ancestors(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .succession
            .iter()
            .filter_map(|s| RootPublic::from_base64(&s.claimed().ok()?.root).ok())
            .map(|r| r.fleet_id())
            .filter(|id| *id != self.fleet)
            .collect();
        ids.dedup();
        ids
    }

    /// Whether `key` is on the removed list.
    pub fn is_removed(&self, key: &Fingerprint) -> bool {
        self.removed.contains(key)
    }

    /// The root key's statement that `key` was removed, when the roster
    /// holds one.
    pub fn removal_for(&self, key: &Fingerprint) -> Option<&SignedRemoval> {
        self.removals
            .iter()
            .find(|s| s.claimed().is_ok_and(|st| st.keys.contains(key)))
    }

    /// Whether a host should let `key` view.
    pub fn admits_viewer(&self, key: &Fingerprint) -> bool {
        !self.is_removed(key)
            && self.members.iter().any(|m| m.viewer == Some(*key))
            && !self.holds_back(key)
    }

    /// Whether `key` is the viewing key of a host-only computer: it compares
    /// rosters with a host, and looks after its own computer's guests, and
    /// is refused everything else.
    pub fn holds_back(&self, key: &Fingerprint) -> bool {
        !self.is_removed(key) && self.members.iter().any(|m| m.host_only == Some(*key))
    }

    /// Whether `key` may look after the guests of the computer whose host
    /// key is `host`: any viewing device, and that computer's own key when
    /// it is host only.
    pub fn looks_after(&self, key: &Fingerprint, host: &Fingerprint) -> bool {
        self.admits_viewer(key)
            || (self.holds_back(key)
                && self
                    .members
                    .iter()
                    .any(|m| m.host == Some(*host) && m.host_only == Some(*key)))
    }

    /// Makes the computer called `name` host only, or lets it open the
    /// fleet's computers again. A host-only computer is no admin device.
    /// Returns whether that changed anything.
    pub fn set_host_only(&mut self, name: &str, on: bool) -> Result<bool, FleetError> {
        let at = self
            .position(name)
            .ok_or_else(|| FleetError::Refused(format!("no device is called {name}")))?;
        let member = &mut self.members[at];
        if member.host.is_none() {
            return Err(FleetError::Refused(format!(
                "{} doesn't share its screen, so it can't be host only",
                member.name
            )));
        }
        if on == member.is_host_only() {
            return Ok(false);
        }
        if on {
            member.host_only = member.viewer.take();
            member.admin = false;
            member.key_offer = None;
            member.door = None;
        } else {
            // A device from before host-only computers signed a list and
            // left the key out of it.
            let Some(key) = member.host_only.take() else {
                return Err(FleetError::Refused(format!(
                    "the fleet's list no longer holds the key {name} opens computers with. On \
                     {name}, run `pace join --share`, or Join a Fleet in the app, and add it \
                     again with its code"
                )));
            };
            member.viewer = Some(key);
        }
        Ok(true)
    }

    /// Takes the viewing key `key` from whichever member has it and gives it
    /// to the computer called `name` as the key it is held back by: pairing
    /// a computer in as host only. A machine that was in the fleet as a
    /// device under another name is that computer now, and is listed once.
    pub fn pair_host_only(
        &mut self,
        name: &str,
        key: Option<Fingerprint>,
    ) -> Result<(), FleetError> {
        self.set_host_only(name, true)?;
        let Some(key) = key else { return Ok(()) };
        for member in &mut self.members {
            if member.viewer == Some(key) {
                member.viewer = None;
                member.admin = false;
                member.key_offer = None;
                member.door = None;
            }
        }
        if let Some(at) = self.position(name) {
            self.members[at].host_only = Some(key);
        }
        self.members.retain(|m| !m.keys().is_empty());
        Ok(())
    }

    /// Whether a viewer should trust a host showing `key`.
    pub fn trusts_host(&self, key: &Fingerprint) -> bool {
        !self.is_removed(key) && self.members.iter().any(|m| m.host == Some(*key))
    }

    /// Whether a host lets `viewer` in, and the reason, for the person,
    /// when not: removed from the fleet, or not in its roster.
    pub fn admits(&self, viewer: &Fingerprint) -> Result<(), String> {
        if self.is_removed(viewer) {
            Err("this device was removed from the fleet".into())
        } else if self.admits_viewer(viewer) {
            Ok(())
        } else if self.holds_back(viewer) {
            Err(crate::exchange::HOST_ONLY_REASON.into())
        } else {
            Err("this device isn't in the computer's fleet list".into())
        }
    }

    /// The member holding `key`, as host or viewer.
    pub fn member_with(&self, key: &Fingerprint) -> Option<&Member> {
        self.member_holding(key)
    }

    /// The member holding `key` in any role: for naming the machine a
    /// device is, never for deciding what a key may do.
    pub fn member_holding(&self, key: &Fingerprint) -> Option<&Member> {
        self.members.iter().find(|m| m.keys().contains(key))
    }

    /// Which of its machine's keys `key` is, where a member lists it.
    pub fn role_of(&self, key: &Fingerprint) -> Option<Role> {
        let member = self.member_holding(key)?;
        if member.host == Some(*key) {
            Some(Role::Host)
        } else if [member.viewer, member.host_only].contains(&Some(*key)) {
            Some(Role::Viewer)
        } else {
            None
        }
    }

    /// The member named `name`.
    pub fn member(&self, name: &str) -> Option<&Member> {
        self.members
            .iter()
            .find(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// Adds `key` to the member called `name`, creating it if needed. A key
    /// it replaces is removed, so a reinstalled machine's old key stops
    /// working. A key that was removed is refused ([`FleetError::KeyRemoved`]):
    /// a removed key stays removed, so nothing made for it (a session)
    /// can come back with it, and a machine that returns
    /// does so with new keys. A name that cannot name a member is refused
    /// ([`FleetError::BadName`]), wherever it came from: no device takes
    /// a roster with one ([`RootPublic::verify`]).
    pub fn enroll(
        &mut self,
        name: &str,
        role: Role,
        key: Fingerprint,
        address: Option<String>,
        now: u64,
    ) -> Result<(), FleetError> {
        if !valid_name(name) {
            return Err(FleetError::BadName);
        }
        if self.is_removed(&key) {
            return Err(FleetError::KeyRemoved(key));
        }
        let index = match self
            .members
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
        {
            Some(i) => i,
            None => {
                self.members.push(Member {
                    name: name.to_owned(),
                    label: None,
                    host: None,
                    viewer: None,
                    host_only: None,
                    address: None,
                    tailnet: None,
                    admin: false,
                    key_offer: None,
                    door: None,
                    added: now,
                    stamps: Stamps::default(),
                });
                self.members.len() - 1
            }
        };
        let member = &mut self.members[index];
        let slot = match role {
            Role::Host => &mut member.host,
            Role::Viewer => &mut member.viewer,
        };
        let replaced = slot.replace(key).filter(|old| *old != key);
        // Enrolled to view, so host only no longer.
        let held_back = match role {
            Role::Host => None,
            Role::Viewer => member.host_only.take().filter(|old| *old != key),
        };
        if address.is_some() {
            member.address = address;
        }
        self.removed.extend(held_back);
        self.removing.extend(held_back.map(|old| (vec![old], true)));
        self.removed.extend(replaced);
        if let Some(old) = replaced {
            self.removing.push((vec![old], true));
            if role == Role::Host {
                // The machine reinstalled stays in its groups.
                self.tidy_groups(Some((old, key)));
            }
        }
        Ok(())
    }

    /// Replaces the host key of the computer called `name` with `new`,
    /// the key that computer proved it made: the old key is refused from
    /// now on, and the roster says the computer lives on under the new one.
    pub fn rekey(&mut self, name: &str, new: Fingerprint, now: u64) -> Result<(), FleetError> {
        let old = self
            .member(name)
            .and_then(|m| m.host)
            .ok_or_else(|| FleetError::Refused(format!("no computer is called {name}")))?;
        self.enroll(name, Role::Host, new, None, now)?;
        if old != new {
            self.rekeyed.push(KeyChange { old, new });
        }
        Ok(())
    }

    /// Whether the roster says the computer with host key `old` lives on
    /// under `new`, through one key change or several.
    pub fn key_became(&self, old: &Fingerprint, new: &Fingerprint) -> bool {
        // Rosters signed apart can each record a change of the same key.
        let (mut seen, mut next) = (vec![*old], vec![*old]);
        while let Some(at) = next.pop() {
            for change in self.rekeyed.iter().filter(|c| c.old == at) {
                if change.new == *new {
                    return true;
                }
                if !seen.contains(&change.new) {
                    seen.push(change.new);
                    next.push(change.new);
                }
            }
        }
        false
    }

    /// Every host key the roster says became `key` ([`Self::key_became`]),
    /// through one change or several: the keys the computer that holds
    /// `key` now signed with before.
    pub fn earlier_keys(&self, key: &Fingerprint) -> Vec<Fingerprint> {
        let (mut found, mut next) = (Vec::new(), vec![*key]);
        while let Some(at) = next.pop() {
            for change in self.rekeyed.iter().filter(|c| c.new == at) {
                if change.old != *key && !found.contains(&change.old) {
                    found.push(change.old);
                    next.push(change.old);
                }
            }
        }
        found
    }

    /// What pairing a machine in under `name`, with host key `host` and
    /// viewing key `viewer`, would take from the member already called
    /// that: its host key or viewing key, where the new one differs. `None`
    /// when nothing would be replaced: no member has the name, the keys are
    /// the same, or the member gains a key it did not have (a viewing
    /// device in the fleet that starts to share its screen). A viewing key
    /// the fleet admits already is left where it is, so it replaces
    /// nothing.
    pub fn pairing_clash(
        &self,
        name: &str,
        host: Fingerprint,
        viewer: Option<Fingerprint>,
    ) -> Option<Clash> {
        let member = self.member(name)?;
        let host = member.host.is_some_and(|old| old != host);
        let viewer = viewer.is_some_and(|new| self.viewer_clash(name, new).is_some());
        (host || viewer).then(|| Clash {
            name: member.name.clone(),
            host,
            viewer,
        })
    }

    /// What adding the viewing key `viewer` under `name` (a device that
    /// joins with its code) would take from the member already called
    /// that: its viewing key, where the new one differs, and with it the
    /// host key of a computer that also shares, since replacing takes the
    /// whole member out ([`Self::admit`]). `None` when no
    /// member has the name, it has this very key, it has no viewing key
    /// yet (a computer that only shares gaining its first), or the fleet
    /// admits the key already under any name, which leaves it where it is.
    pub fn viewer_clash(&self, name: &str, viewer: Fingerprint) -> Option<Clash> {
        let member = self.member(name)?;
        (!self.admits_viewer(&viewer) && member.viewer.is_some_and(|old| old != viewer)).then(
            || Clash {
                name: member.name.clone(),
                host: member.host.is_some(),
                viewer: true,
            },
        )
    }

    /// The change adding a device that only views makes: the viewing key
    /// enrolled under `name`. With `replacing` (the admin chose to replace
    /// the member already called `name`), that member is taken out first,
    /// as [`Self::pair`] takes it: every key of the machine it was is
    /// refused from now on, a host key it had included, and nothing it was
    /// passes to the device that takes its name. Not that it was an admin
    /// device, above all: a replacement the person adds as a viewing device
    /// only would otherwise be signed in as an admin device by its name.
    ///
    /// A key that was removed before is refused ([`FleetError::KeyRemoved`]),
    /// and the roster is left as it was.
    pub fn admit(
        &mut self,
        name: &str,
        viewer: Fingerprint,
        replacing: bool,
        now: u64,
    ) -> Result<(), FleetError> {
        if self.is_removed(&viewer) {
            return Err(FleetError::KeyRemoved(viewer));
        }
        if replacing && let Some(index) = self.position(name) {
            let old = self.members.remove(index);
            let gone = old
                .keys()
                .into_iter()
                .filter(|k| *k != viewer)
                .collect::<Vec<_>>();
            self.removed.extend(&gone);
            self.removing.push((gone, true));
            self.tidy_groups(None);
        }
        self.enroll(name, Role::Viewer, viewer, None, now)
    }

    /// The change pairing makes: the host key, and the viewing key when the
    /// host proved one, enrolled under `name`. A viewing key the fleet
    /// admits already, under any name, stays where it is. With `replacing`
    /// (the admin chose to replace the member already called `name`), that
    /// member is taken out first, so every key of the machine it was is
    /// refused from now on: the host key the new one takes the place of,
    /// and the viewing key the new machine may not bring.
    ///
    /// A key that was removed before is refused ([`FleetError::KeyRemoved`]),
    /// and the roster is left as it was.
    pub fn pair(
        &mut self,
        name: &str,
        host: Fingerprint,
        viewer: Option<Fingerprint>,
        address: Option<String>,
        replacing: bool,
        now: u64,
    ) -> Result<(), FleetError> {
        for key in std::iter::once(host).chain(viewer) {
            if self.is_removed(&key) {
                return Err(FleetError::KeyRemoved(key));
            }
        }
        // The host key of the member this machine takes the place of.
        let mut moved = None;
        if replacing && let Some(index) = self.position(name) {
            // The keys the new machine brings again are not refused.
            let old = self.members.remove(index);
            moved = old.host.filter(|was| *was != host);
            let gone = old
                .keys()
                .into_iter()
                .filter(|k| *k != host && Some(*k) != viewer)
                .collect::<Vec<_>>();
            self.removed.extend(&gone);
            self.removing.push((gone, true));
        }
        self.enroll(name, Role::Host, host, address, now)?;
        if let Some(viewer) = viewer
            && !self.admits_viewer(&viewer)
        {
            self.enroll(name, Role::Viewer, viewer, None, now)?;
        }
        // The machine that takes its place takes its groups.
        if let Some(was) = moved {
            self.tidy_groups(Some((was, host)));
        }
        Ok(())
    }

    pub(super) fn position(&self, name: &str) -> Option<usize> {
        self.members
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))
    }

    /// Notes the tailnet address of the member called `name`. Returns
    /// whether that changed anything.
    pub fn set_tailnet(&mut self, name: &str, ip: IpAddr) -> bool {
        match self
            .members
            .iter_mut()
            .find(|m| m.name.eq_ignore_ascii_case(name))
        {
            Some(m) if m.tailnet != Some(ip) => {
                m.tailnet = Some(ip);
                true
            }
            _ => false,
        }
    }

    /// Gives the member called `name` the name `to`, and what a person
    /// reads as its name (`label`, as typed; `None` when that is `to`).
    /// Its keys, its groups and where it is reached stay as they are.
    /// Returns its old name.
    pub fn rename(
        &mut self,
        name: &str,
        to: &str,
        label: Option<&str>,
    ) -> Result<String, FleetError> {
        if !valid_name(to) {
            return Err(FleetError::BadName);
        }
        let label = shown_label(to, label)?;
        let at = self
            .position(name)
            .ok_or_else(|| FleetError::Refused(format!("no device is called {name}")))?;
        if let Some(other) = self.position(to)
            && other != at
        {
            return Err(FleetError::Refused(format!(
                "a device is called {} already",
                self.members[other].name
            )));
        }
        self.members[at].label = label;
        Ok(std::mem::replace(&mut self.members[at].name, to.to_owned()))
    }

    /// Gives the member called `name` what a person reads as its name, as
    /// typed (`None`: its name). Returns whether that changed anything.
    pub fn set_label(&mut self, name: &str, label: Option<&str>) -> Result<bool, FleetError> {
        let at = self
            .position(name)
            .ok_or_else(|| FleetError::Refused(format!("no device is called {name}")))?;
        let label = shown_label(&self.members[at].name, label)?;
        let member = &mut self.members[at];
        let changed = member.label != label;
        member.label = label;
        Ok(changed)
    }

    /// Takes the member called `name` out and refuses its keys from now on.
    pub fn remove(&mut self, name: &str) -> Option<Member> {
        let index = self
            .members
            .iter()
            .position(|m| m.name.eq_ignore_ascii_case(name))?;
        let member = self.members.remove(index);
        let keys = member.keys();
        self.removed.extend(&keys);
        self.removing.push((keys, false));
        self.tidy_groups(None);
        Some(member)
    }
}

impl Default for Roster {
    fn default() -> Self {
        Self::new()
    }
}

/// One computer's host key replaced by another ([`Roster::rekey`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChange {
    pub old: Fingerprint,
    pub new: Fingerprint,
}

/// A group a person named: Home, Lab, Render Farm. A computer is in any
/// number of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// Shown as typed, unique ignoring case ([`valid_group_name`]).
    pub name: String,
    /// Its computers, by host key.
    pub computers: Vec<Fingerprint>,
}

/// Whether `name` can name a group: 1 to 32 characters of letters, digits,
/// spaces and `.-_'&+`, starting and ending with neither a space nor a
/// mark, so it is safe to show and to type after `--group`.
pub fn valid_group_name(name: &str) -> bool {
    let count = name.chars().count();
    (1..=32).contains(&count)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " .-_'&+".contains(c))
        && name.chars().next().is_some_and(char::is_alphanumeric)
        && name.chars().last().is_some_and(|c| c.is_alphanumeric())
}

fn bad_group_name(name: &str) -> String {
    format!(
        "{name:?} can't name a group: use 1 to 32 letters, digits and spaces (and . - _ ' & +), \
         starting and ending with a letter or digit"
    )
}

/// The most a member's label may be, in characters.
pub const LABEL_MAX: usize = 48;

/// Whether `label` can be what a person reads as a device's name: 1 to
/// [`LABEL_MAX`] characters, none of them a control or a mark that moves
/// text, starting and ending with something other than a space.
pub fn valid_label(label: &str) -> bool {
    let count = label.chars().count();
    (1..=LABEL_MAX).contains(&count)
        && label.trim() == label
        && pace_protocol::text::shown(label) == label
}

/// `label` as a member keeps it: `None` when it says no more than `name`
/// does (the same, but for case) or there is none.
pub(crate) fn shown_label(name: &str, label: Option<&str>) -> Result<Option<String>, FleetError> {
    let Some(label) = label.map(str::trim).filter(|l| !l.is_empty()) else {
        return Ok(None);
    };
    if !valid_label(label) {
        return Err(FleetError::BadName);
    }
    Ok((label != name).then(|| label.to_owned()))
}

/// A member that pairing would take keys from: another machine with the
/// same name, or this machine reinstalled with new keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clash {
    /// The member's name as the roster has it.
    pub name: String,
    /// Its host key would be replaced.
    pub host: bool,
    /// Its viewing key would be replaced.
    pub viewer: bool,
}

impl Clash {
    /// Which of its keys, in words.
    pub fn keys(&self) -> &'static str {
        match (self.host, self.viewer) {
            (true, true) => "host and viewing keys",
            (true, false) => "host key",
            _ => "viewing key",
        }
    }

    /// The keys it has that differ, in a sentence: "a different host key".
    pub fn different(&self) -> &'static str {
        match (self.host, self.viewer) {
            (true, true) => "different host and viewing keys",
            (true, false) => "a different host key",
            _ => "a different viewing key",
        }
    }
}

/// Which of a machine's keys a roster entry is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    Viewer,
}
