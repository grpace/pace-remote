//! This device and its fleet: the host list the roster gives,
//! keeping the roster current, and leaving. The rules (what a roster must
//! say before it is taken, which hosts are trusted) are `pace-network`'s; this
//! is only what a phone needs around them.

use crate::{ClientError, Device, SavedHost, failed, hosts, runtime};
use pace_network::lock::Locked;
use pace_network::{
    Identity, NetError, ServerTrust, exchange,
    fleet::{FleetDir, Standing},
};
use pace_protocol::control::Purpose;
use std::{sync::Arc, time::Duration};

/// Where this device stands with a fleet.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum FleetStatus {
    /// In no fleet: each host admits this device after `pace-host
    /// authorize`, and host keys are trusted on first use.
    Local,
    /// In a fleet. `name` is this device's name in the roster; `None` if
    /// the roster no longer lists it (it was removed).
    Member {
        /// The fleet's ID.
        fleet_id: String,
        /// The version of the roster this device holds.
        roster_version: u64,
        /// This device's name in the roster.
        name: Option<String>,
    },
}

/// What this device knows of its own removal from the fleet it holds,
/// for the app's Removed From Your Fleet screen. Only a roster the fleet's
/// root key signed puts a device here (`pace_network::exchange`).
#[derive(Debug, Clone, uniffi::Record)]
pub struct FleetRemoval {
    /// The ID of the fleet it was removed from.
    pub fleet_id: String,
    /// The name it had, when it recorded that.
    pub name: Option<String>,
    /// Another member has that name now: it was replaced.
    pub replaced: bool,
    /// The roster version that removed it.
    pub roster_version: u64,
    /// When this device learned of it, in seconds since the Unix epoch.
    pub learned: Option<u64>,
    /// It was left out when the fleet was taken over with its recovery
    /// code: the fleet's ID under the new root key. Checked here through
    /// the chain from the root key this device holds.
    pub taken_over_as: Option<String>,
    /// That take-over also made a new recovery code, so the one this
    /// device's fleet had no longer takes it back.
    pub new_code: bool,
}

/// A host in the app's list.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostEntry {
    /// Its name in the fleet: what opens it, and its address's name.
    pub name: String,
    /// What a person reads as its name ("Family PC"): what they typed,
    /// else `name`. Every card, tab and title shows this.
    pub label: String,
    /// Tailnet name or address with port, as `host:port`.
    pub address: String,
    /// The roster gave no address, so this one is a
    /// guess from its name (`name:47600`) unless the user set one.
    pub address_guessed: bool,
    /// Its operating system (`linux`, `windows`, `macos`), as its last
    /// wake card said; empty when it has not said.
    pub os: String,
    /// What kind of machine it says it is (`desktop`, `laptop`, `server`),
    /// as the same card said; empty when it has not said.
    pub chassis: String,
    /// The groups it is in, as the roster names them.
    pub groups: Vec<String>,
    /// What it may do in the fleet.
    pub role: crate::FleetRole,
}

/// A group of the fleet's computers (Home, Lab), as the roster has it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FleetGroup {
    pub name: String,
    /// Its computers, by name.
    pub computers: Vec<String>,
}

/// Where [`Device::chosen_name`] is kept.
const CHOSEN_NAME: &str = "chosen-name";

/// The name to offer a device: its own, as its system writes it ("Sam's
/// Pixel"), which the fleet keeps to show; empty when it is a model code or
/// a generic word, so the person names it.
#[uniffi::export]
pub fn suggest_member_name(device_name: String) -> String {
    let name = device_name.trim();
    // A name a person gave the device ("Sam's Pixel", "Kitchen") is
    // offered; a model code ("SM-S918U", "sdk_gphone64_x86_64") or the
    // system's generic word ("iPhone") names nobody's phone, so the field
    // starts empty, with its example.
    let generic = ["iphone", "ipad", "android", "phone", "tablet"];
    let personal = name.contains([' ', '\'', '\u{2019}'])
        || (name.chars().all(char::is_alphabetic)
            && !generic.contains(&name.to_lowercase().as_str()));
    match member_name(name) {
        Some(_) if personal => name.to_owned(),
        _ => String::new(),
    }
}

/// The fleet's name for what a person typed (`pace_cli::slug`): its
/// address and `ssh` name. What they typed is kept to show.
pub(crate) fn member_name(typed: &str) -> Option<String> {
    pace_cli::slug(typed)
}

#[uniffi::export]
impl Device {
    /// What a person reads as the member `name`'s name ("Family PC"):
    /// what they typed, else `name`. `name` itself stays what opens it and
    /// what its address is made of.
    pub fn shown_name(&self, name: String) -> String {
        self.fleet_dir()
            .load()
            .ok()
            .flatten()
            .and_then(|f| f.roster.member(&name).map(|m| m.shown().to_owned()))
            .unwrap_or(name)
    }
}

impl Device {
    /// Compares rosters with the fleet's hosts, taking a newer one if any
    /// has it. Returns a line for the user. Blocks; call it off the main
    /// thread.
    pub fn sync_fleet(&self) -> Result<String, ClientError> {
        let dir = self.fleet_dir();
        let Some(fleet) = dir
            .load()
            .map_err(|e| failed(format!("Couldn't read the fleet: {e}")))?
        else {
            return Err(failed("This device is in no fleet."));
        };
        let before = fleet.roster.version;
        let targets: Vec<String> = self.host_entries().into_iter().map(|h| h.address).collect();
        if targets.is_empty() {
            return Ok("The fleet's list has no computers yet.".to_owned());
        }
        let code = self.fleet_name();
        let reached = runtime().block_on(async {
            let jobs: Vec<_> = targets
                .into_iter()
                .map(|address| {
                    let job = exchange_with(dir.clone(), self.identity(), address, code.clone());
                    tokio::spawn(tokio::time::timeout(Duration::from_secs(8), job))
                })
                .collect();
            let mut reached = 0;
            for job in jobs {
                if let Ok(Ok(Ok(_))) = job.await {
                    reached += 1;
                }
            }
            reached
        });
        let after = dir
            .load()
            .ok()
            .flatten()
            .map_or(before, |f| f.roster.version);
        let said = match (reached, after > before) {
            (0, _) => "No computer answered, so your fleet's list didn't change.".to_owned(),
            (_, true) => format!("Updated to version {after} of your fleet's list."),
            (_, false) => format!("Your fleet's list is up to date (version {after})."),
        };
        Ok(match self.settle_root_key() {
            Some(crate::flow::Effect::Notice { notice }) => {
                format!("{said} {}. {}", notice.title, notice.detail)
            }
            _ => said,
        })
    }

    pub(crate) fn fleet_dir(&self) -> FleetDir {
        match &self.desk {
            Some(desk) => desk.paths().fleet,
            None => FleetDir::new(self.dir.join("fleet")),
        }
    }

    /// Sets this device's fleet and keys aside for new ones, as leaving
    /// does: a fleet never admits a key it removed again.
    pub(crate) fn set_aside(&self) -> Result<(), ClientError> {
        let Some(desk) = &self.desk else {
            return self.leave_fleet();
        };
        let paths = desk.paths();
        pace_cli::leave(&paths)
            .map_err(|e| failed(format!("Couldn't set the old fleet aside: {e:#}")))?;
        let identity = paths
            .viewer()
            .map_err(|e| failed(format!("Couldn't make this device's new key: {e:#}")))?;
        *self.identity.locked() = Arc::new(identity);
        Ok(())
    }

    /// The name the person last gave this device, as typed ("Mom's PC"):
    /// kept beside the fleet, so leaving a fleet, starting over or using
    /// the recovery code offers it again rather than the system's name.
    pub(crate) fn chosen_name(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join(CHOSEN_NAME))
            .ok()
            .map(|n| n.trim().to_owned())
            .filter(|n| !n.is_empty())
    }

    /// Keeps `typed` as [`Self::chosen_name`].
    pub(crate) fn choose_name(&self, typed: &str) {
        let typed = typed.trim();
        if typed.is_empty() {
            return;
        }
        if let Err(e) = std::fs::create_dir_all(&self.dir)
            .and_then(|()| std::fs::write(self.dir.join(CHOSEN_NAME), typed))
        {
            tracing::debug!("couldn't keep this device's name: {e}");
        }
    }

    /// This device's name in its fleet; empty in no fleet, and when the
    /// roster does not list it.
    pub(crate) fn fleet_name(&self) -> String {
        let key = self.identity().fingerprint();
        match self.fleet_dir().load() {
            Ok(Some(fleet)) => fleet
                .roster
                .member_with(&key)
                .map(|m| m.name.clone())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }
}

#[uniffi::export]
impl Device {
    /// Where this device stands with a fleet now.
    pub fn fleet_status(&self) -> FleetStatus {
        // A join that wrote the fleet's files and still keeps the fleet
        // key is not done: in a fleet once it is.
        if self.joining() {
            return FleetStatus::Local;
        }
        let dir = self.fleet_dir();
        let key = self.identity().fingerprint();
        match dir.load() {
            Ok(Some(fleet)) => {
                let name = fleet.roster.member_with(&key).map(|m| m.name.clone());
                FleetStatus::Member {
                    fleet_id: fleet.id(),
                    roster_version: fleet.roster.version,
                    name,
                }
            }
            _ => FleetStatus::Local,
        }
    }

    /// Whether the fleet this device holds removed it (or replaced it),
    /// with what it recorded of that; `None` while it is a member, or in
    /// no fleet.
    pub fn removal(&self) -> Option<FleetRemoval> {
        let key = self.identity().fingerprint();
        match self.fleet_dir().standing(&[key]) {
            Ok(Some(Standing::Removed(r))) => Some(FleetRemoval {
                fleet_id: r.fleet,
                name: r.name,
                replaced: r.replaced,
                roster_version: r.version,
                learned: r.learned,
                new_code: r.taken_over.as_ref().is_some_and(|t| t.new_code),
                taken_over_as: r.taken_over.map(|t| t.fleet),
            }),
            _ => None,
        }
    }

    /// Leaves the fleet: forgets its roster and root key on this device,
    /// and sets its key aside for a new one, so it joins again with that (a
    /// fleet never admits a key it removed again). Hosts still list the old
    /// key until an admin removes it with `pace remove`.
    pub fn leave_fleet(&self) -> Result<(), ClientError> {
        // The root key goes with the fleet: it opens nothing anywhere else.
        if let Some(store) = self.root_store.locked().clone() {
            store.delete();
        }
        match std::fs::remove_dir_all(self.dir.join("fleet")) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(format!("Couldn't leave the fleet: {e}"))),
        }
        self.new_identity()
    }

    /// Brings the root key kept here in line with the fleet's list
    /// ([`pace_cli::settle_root_key`]): takes it when an admin device is
    /// offering it to this device (Make Admin there), deletes it when the
    /// list no longer makes this device an admin device. What to say when
    /// something changed, as a notice; `None` otherwise. Blocks briefly
    /// when a key is offered, and may ask the person how the key is to be
    /// kept: call it off the main thread, after checking the computers.
    pub fn settle_root_key(&self) -> Option<crate::flow::Effect> {
        use crate::flow::{Effect, Tone};
        let notice = |tone, title: &str, detail: String| {
            Some(Effect::Notice {
                notice: crate::kit::notice(tone, title.to_owned(), detail),
            })
        };
        let this = crate::flows::words::This::of(self);
        let paths = self.paths();
        // The offer the person turned down (the passphrase question,
        // closed): not asked about again until an admin device makes
        // another.
        let offered = pace_cli::key_offered_here(&paths);
        if offered.is_some() && *self.declined.locked() == offered {
            return None;
        }
        // Only a device that can keep the key (a phone with a passcode)
        // comes for it: otherwise it would be named an admin device
        // holding none.
        if offered.is_some()
            && let Err(e) = self.can_keep_root_key()
        {
            *self.declined.locked() = offered;
            return notice(
                Tone::Warning,
                "The fleet key wasn't taken",
                format!(
                    "An admin device is offering {} the fleet key, and it can't keep one: {} Make \
                        Admin on that device offers it again.",
                    this.lower(),
                    self.sentence(&e.to_string())
                ),
            );
        }
        let settled = runtime().block_on(pace_cli::settle_root_key(&paths));
        paths.done_with_root_key();
        match settled {
            Ok(Some(pace_cli::KeySettled::Taken { by })) => notice(
                Tone::Live,
                &format!("{} is an admin device", this.upper()),
                format!(
                    "It took the fleet key from {by}: it can add and remove devices, as {by} can. \
                        If it's lost or stolen, remove it from another admin device."
                ),
            ),
            Ok(Some(pace_cli::KeySettled::Dropped)) => notice(
                Tone::Good,
                "No longer an admin device",
                format!(
                    "{} is no longer an admin device, so its copy of the fleet key is deleted. It \
                        can still open your computers.",
                    this.lower()
                ),
            ),
            Ok(None) => None,
            // The person was asked how the key is to be protected here,
            // and closed the question: the key stays where it is.
            Err(e)
                if matches!(
                    e.downcast_ref::<pace_network::fleet::FleetError>(),
                    Some(pace_network::fleet::FleetError::Key(
                        pace_network::keystore::KeyError::Declined(_)
                    ))
                ) =>
            {
                *self.declined.locked() = offered;
                notice(
                    Tone::Good,
                    "The fleet key wasn't taken",
                    format!(
                        "An admin device is offering {} the fleet key, but no passphrase was \
                            chosen for it here. Make Admin on that device offers it again.",
                        this.lower()
                    ),
                )
            }
            // The offer may have ended, or its device be away: the next
            // check tries again while the roster still offers it.
            Err(e) => {
                tracing::debug!("the fleet's key was not settled: {e:#}");
                None
            }
        }
    }

    /// The fleet's groups, in the roster's order, each with its computers.
    pub fn fleet_groups(&self) -> Vec<FleetGroup> {
        let Ok(Some(fleet)) = self.fleet_dir().load() else {
            return Vec::new();
        };
        fleet
            .roster
            .groups
            .iter()
            .map(|g| FleetGroup {
                name: g.name.clone(),
                computers: fleet
                    .roster
                    .in_group(g)
                    .iter()
                    .map(|m| m.name.clone())
                    .collect(),
            })
            .collect()
    }

    /// The hosts to show: the roster's hosts by their fleet names.
    pub fn host_entries(&self) -> Vec<HostEntry> {
        let mut out = Vec::new();
        if let Ok(Some(fleet)) = self.fleet_dir().load() {
            let mut members: Vec<_> = fleet
                .roster
                .members
                .iter()
                .filter(|m| m.host.is_some_and(|k| !fleet.roster.is_removed(&k)))
                .collect();
            members.sort_by_key(|m| m.name.to_ascii_lowercase());
            let set_addresses: Vec<_> = pace_cli::saved_hosts_in(&self.saved_path())
                .into_iter()
                .filter(|s| s.member.is_some())
                .collect();
            for member in members {
                let set = pace_cli::set_address_for(&set_addresses, member);
                let from_roster = member
                    .address
                    .as_deref()
                    .and_then(|a| hosts::normalize(a).ok());
                let (address, guessed) = match (set, from_roster) {
                    (Some(set), _) => (set.to_owned(), false),
                    (None, Some(address)) => (address, false),
                    (None, None) => (
                        format!(
                            "{}:{}",
                            member.name.to_ascii_lowercase(),
                            pace_protocol::DEFAULT_PORT
                        ),
                        true,
                    ),
                };
                let (os, chassis) = member
                    .host
                    .and_then(|key| pace_network::wake::known_for(&self.fleet_dir(), &key))
                    .map(|known| (known.facts.os, known.facts.chassis.word().to_owned()))
                    .unwrap_or_default();
                out.push(HostEntry {
                    name: member.name.clone(),
                    label: member.shown().to_owned(),
                    address,
                    address_guessed: guessed,
                    os,
                    chassis,
                    groups: fleet.roster.groups_of(member),
                    role: crate::FleetRole::of(member),
                });
            }
        }
        out
    }

    /// Sets the address a fleet host is reached at from this device, for a
    /// roster that has none for it (or the wrong one for a phone).
    pub fn set_fleet_host_address(
        &self,
        member: String,
        address: String,
    ) -> Result<Vec<HostEntry>, ClientError> {
        let address = hosts::normalize(&address).map_err(failed)?;
        // Kept by the computer's host key, so a rename keeps it.
        let host_key = self
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .and_then(|f| f.roster.member(&member).and_then(|m| m.host))
            .map(|k| k.to_string());
        {
            let _lock = self.hosts.locked();
            let mut list = hosts::read_saved(&self.saved_path());
            list.retain(|h| {
                h.member.as_deref() != Some(member.as_str())
                    && (host_key.is_none() || h.host_key != host_key)
            });
            list.push(SavedHost {
                name: member.clone(),
                address,
                member: Some(member),
                host_key,
            });
            hosts::write_saved(&self.saved_path(), &list).map_err(failed)?;
        }
        Ok(self.host_entries())
    }
}

/// One fleet exchange with the host at `address`, for nothing but the
/// rosters: completes a join by first use, or takes a newer roster.
/// Why an exchange with a computer did not happen: it answered and said
/// no (`refused`: a step is needed, which `why` says), or it was not
/// reached (a name not found, no answer, a connection that dropped).
pub(crate) struct NotExchanged {
    pub why: String,
    pub refused: bool,
}

impl NotExchanged {
    fn unanswered(why: String) -> Self {
        Self {
            why,
            refused: false,
        }
    }
}

/// [`exchange_checked`], with only the words.
pub(crate) async fn exchange_with(
    dir: FleetDir,
    identity: Arc<Identity>,
    address: String,
    code: String,
) -> Result<exchange::Exchanged, String> {
    exchange_checked(dir, identity, address, code)
        .await
        .map_err(|e| e.why)
}

pub(crate) async fn exchange_checked(
    dir: FleetDir,
    identity: Arc<Identity>,
    address: String,
    code: String,
) -> Result<exchange::Exchanged, NotExchanged> {
    // Over the tailnet, or wherever on the local network it says it is
    // (`crate::ways`).
    let addr = crate::ways::find(&dir, &identity, "", &address, false)
        .await
        .map_err(NotExchanged::unanswered)?
        .addr;
    let own = identity.fingerprint();
    let said = |e: NetError| match e {
        NetError::KeyRefused(_) => {
            let _ = &code;
            format!(
                "{address} doesn't have this device in its fleet yet. If an admin device already \
                 added it, open Pace Remote there, then try again."
            )
        }
        NetError::Unreachable(_) => format!(
            "No answer from {address}. Check that it's on and sharing, and that this device can \
             reach it: your tailnet, or the same local network."
        ),
        other => format!("{address}: {other}"),
    };
    let words = |e: NetError| NotExchanged {
        refused: matches!(
            e,
            NetError::KeyRefused(_)
                | NetError::HostKeyChanged { .. }
                | NetError::Refused(_)
                | NetError::Fleet(_)
                | NetError::Removed { .. }
                | NetError::HostRemoved { .. }
        ),
        why: said(e),
    };
    let session = pace_network::connect(addr, &identity, ServerTrust::FirstUse)
        .await
        .map_err(words)?;
    let result = exchange::client(&session.conn, &dir, own, session.peer, Purpose::Sync)
        .await
        .map_err(|e| match e {
            NetError::Lost(e) => words(pace_network::explain(e, own)),
            e => words(e),
        });
    session.conn.close(0u32.into(), b"done");
    result
}
