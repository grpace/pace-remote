//! What every change to the fleet shares: where this device keeps the
//! fleet's root key (a phone's Keychain, through the [`RootKeyStore`] its
//! app gives; a desktop's own store), its places and its resolver, taking
//! a newer roster before a change and passing the new one on after, and
//! the fleet as the lists show it.
//!
//! The changes themselves, with every word they say, are the flows
//! (`crate::flows`), over the same `pace-cli` functions the `pace`
//! command runs.

use crate::{ClientError, Device, failed, flow::Problem, hosts, runtime};
use pace_cli::{Paths, Resolver, Target};
use pace_network::lock::Locked;
use pace_network::{fleet::Member, join::JoinCode};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

/// Where the app keeps the fleet's root key: the Keychain, for this
/// device only. `load` may ask the person (Face ID); `holds` must not.
#[uniffi::export(with_foreign)]
pub trait RootKeyStore: Send + Sync {
    /// The key, as PKCS#8 DER, or `None` when there is none. `to` is the
    /// change it is read for, for the system's question to say: one line
    /// that reads after "to", as in "remove studio from your fleet". When
    /// `fresh_auth` is true (destructive or high-impact changes), the store
    /// MUST prompt the person afresh and never reuse an unlocked session.
    fn load(&self, to: String, fresh_auth: bool) -> Result<Option<Vec<u8>>, ClientError>;
    /// Keeps the key, given as PKCS#8 DER, in place of any kept before.
    fn save(&self, pkcs8: Vec<u8>) -> Result<(), ClientError>;
    /// Whether a key is kept, without reading it.
    fn holds(&self) -> bool;
    /// Forgets the key.
    fn delete(&self);
    /// One use of the key is over (a change signed, the activity read): the
    /// next use asks the person again.
    fn forget(&self);
    /// Whether this device can keep a root key at all (it has a
    /// passcode), asked before it joins a fleet as an admin
    /// device. Asks the
    /// person nothing.
    fn ready(&self) -> Result<(), ClientError>;
}

/// The app's store, as `pace-cli` asks for one.
struct Store(Arc<dyn RootKeyStore>);

impl pace_cli::RootStore for Store {
    fn load(&self, to: &str, fresh_auth: bool) -> anyhow::Result<Option<Vec<u8>>> {
        self.0
            .load(to.to_owned(), fresh_auth)
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
    fn save(&self, pkcs8: &[u8]) -> anyhow::Result<()> {
        self.0
            .save(pkcs8.to_vec())
            .map_err(|e| anyhow::anyhow!("{e}"))
    }
    fn holds(&self) -> bool {
        self.0.holds()
    }
    fn delete(&self) {
        self.0.delete()
    }
    fn done(&self) {
        // Mobile RootKeyStore keeps its foreground Admin Unlock session across
        // routine fleet changes until backgrounding, screen lock, expiry, or
        // explicit Lock Now. Destructive actions always require fresh auth.
    }
}

/// A store with nothing in it, until the app gives its own.
struct Empty;

impl RootKeyStore for Empty {
    fn load(&self, _to: String, _fresh_auth: bool) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(None)
    }
    fn save(&self, _: Vec<u8>) -> Result<(), ClientError> {
        Err(failed("This app has nowhere to keep the fleet key."))
    }
    fn holds(&self) -> bool {
        false
    }
    fn delete(&self) {}
    fn forget(&self) {}
    fn ready(&self) -> Result<(), ClientError> {
        Err(failed("This app has nowhere to keep the fleet key."))
    }
}

/// One change's use of the root key: when it ends, however it ends, the
/// store forgets the person's check, so each change asks for its own.
pub(crate) struct KeyUse(Paths);

impl Drop for KeyUse {
    fn drop(&mut self) {
        self.0.done_with_root_key();
    }
}

/// What a fleet member is, for the lists.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FleetMember {
    /// Its name in the fleet.
    pub name: String,
    /// What a person reads as its name: what they typed, else `name`.
    pub label: String,
    /// It shares a screen (a computer).
    pub computer: bool,
    /// It opens computers (a device).
    pub views: bool,
    /// It is an admin device.
    pub admin: bool,
    /// This device.
    pub this_device: bool,
    /// Where the roster says it is, when it says.
    pub address: Option<String>,
    /// When it joined, in Unix seconds.
    pub added: u64,
}

/// Whether the fleet can be got back if this device is lost.
#[derive(Debug, Clone, uniffi::Record)]
pub struct WayBack {
    /// The fleet has a recovery code.
    pub code: bool,
    /// Admin devices, this one included.
    pub managers: u32,
}

/// The fleet as an admin device sees it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ManagedFleet {
    /// This device holds the root key (the roster names it an admin device, and
    /// it keeps the key).
    pub manages: bool,
    /// The roster names this device an admin device, but this device holds no
    /// key: wiped, restored from a backup, or a key the recovery code
    /// replaced (docs/security.md).
    pub lost_key: bool,
    /// This device was an admin device under a root key the recovery code
    /// has since replaced (on another device, which kept this one as a
    /// member): it manages nothing until a device that does makes it an admin device again. The dead key is deleted from the Keychain.
    pub replaced_key: bool,
    /// The ways back the fleet has, should its admin devices be lost.
    pub way_back: WayBack,
    /// Every member of the fleet.
    pub members: Vec<FleetMember>,
    /// The version of the roster this was read from.
    pub roster_version: u64,
}

/// What a change did: a title, what happened, and whether every computer
/// knows yet.
#[derive(Debug, Clone)]
pub(crate) struct Done {
    pub title: String,
    pub detail: String,
    /// Computers that did not answer, so do not know yet.
    pub missed: Vec<String>,
}

impl Done {
    /// The notice that says it: a warning while a computer has yet to
    /// hear, else `tone`.
    pub(crate) fn notice(&self, tone: crate::flow::Tone) -> crate::flow::Effect {
        crate::flow::Effect::Notice {
            notice: crate::kit::notice(
                if self.missed.is_empty() {
                    tone
                } else {
                    crate::flow::Tone::Warning
                },
                self.title.clone(),
                self.detail.clone(),
            ),
        }
    }
}

impl Device {
    /// `text` as a sentence for the person, a member's name at its start
    /// left as the fleet's list writes it (reading the list tells
    /// [`pace_protocol::text`] its names). Nothing in it draws lines of its
    /// own: much of it came from another machine.
    pub(crate) fn sentence(&self, text: &str) -> String {
        let _ = self.fleet_dir().load();
        pace_protocol::text::sentence(&pace_protocol::text::shown(text))
    }

    /// A failure, as a sentence for the person: anyhow's chain.
    pub(crate) fn said(&self, e: &anyhow::Error) -> String {
        self.sentence(&format!("{e:#}"))
    }

    /// Where this device keeps what it remembers as a guest (the name it
    /// last gave): beside its key.
    pub(crate) fn guest_dir(&self) -> std::path::PathBuf {
        self.dir.clone()
    }

    pub(crate) fn problem(&self, title: impl Into<String>, e: &anyhow::Error) -> Problem {
        Problem::new(title, self.said(e))
    }

    /// The app's root key store, or one that keeps nothing.
    pub(crate) fn root_store(&self) -> Arc<dyn RootKeyStore> {
        self.root_store
            .locked()
            .clone()
            .unwrap_or_else(|| Arc::new(Empty))
    }

    /// Whether this device can keep the fleet's root key: a phone with no
    /// passcode cannot. A desktop's own store always can.
    pub(crate) fn can_keep_root_key(&self) -> Result<(), ClientError> {
        match self.desk {
            Some(_) => Ok(()),
            None => self.root_store().ready(),
        }
    }

    /// The root key's use for one change ([`KeyUse`]).
    pub(crate) fn key_use(&self) -> KeyUse {
        KeyUse(self.paths())
    }

    /// This device's places, as `pace-cli` takes them.
    pub(crate) fn paths(&self) -> Paths {
        match &self.desk {
            Some(desk) => desk.paths(),
            None => Paths::for_phone(&self.dir, Arc::new(Store(self.root_store()))),
        }
    }

    /// This device's address on the tailnet; `None` when Tailscale is not
    /// connected here, even on a cellular network whose own addresses fall
    /// in the same range ([`hosts::own_tailnet_ip`]).
    pub(crate) fn tailnet_ip(&self) -> Option<IpAddr> {
        match &self.desk {
            Some(desk) => desk.tailnet()?.ok()?.ip,
            // The Tailscale app's, else that of the one built into this
            // app, as it last stood (`pace_network::tailnet::choose`).
            None => hosts::own_tailnet_ip().or_else(|| {
                let me = pace_network::tailnet::chosen()?.me?;
                pace_cli::tailnet_ip(&me.addresses)
            }),
        }
    }

    /// Where this device waits to join and offers the fleet's key: on a
    /// phone its tailnet address while the Tailscale app is connected
    /// there; on a desktop wherever `pace-cli` finds its own, or a
    /// stand-in's. `None` leaves it to `pace-cli`: the built-in
    /// Tailscale's address when that is connected, else this device's
    /// address on its local network.
    pub(crate) fn join_listen(&self) -> Result<Option<SocketAddr>, Problem> {
        match &self.desk {
            Some(desk) => Ok(desk.join_listen()),
            None if self.listen_at.locked().is_some() => Ok(*self.listen_at.locked()),
            None => Ok(hosts::own_tailnet_ip()
                .map(|ip| SocketAddr::new(ip, pace_network::join::DEFAULT_PORT))),
        }
    }

    /// How a fleet computer's name becomes an address. On a phone: the
    /// address this phone reaches it at (the roster's, or one set here),
    /// looked up with the phone's own resolver and held to the tailnet.
    pub(crate) fn resolver(&self) -> Resolver {
        if let Some(desk) = &self.desk {
            return desk.resolver();
        }
        let entries = self.host_entries();
        let roster = self
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .map(|f| f.roster.members)
            .unwrap_or_default();
        let fleet = self.fleet_dir();
        let here: Vec<(String, String, String)> = roster
            .iter()
            .filter_map(|m| {
                let mine = entries.iter().find(|e| e.name == m.name)?;
                Some((
                    m.address.clone().unwrap_or_default(),
                    mine.address.clone(),
                    m.name.clone(),
                ))
            })
            .collect();
        Arc::new(move |name: String| {
            // By its member's name too: an address set on this device is
            // not the roster's, and the local network knows it by its key.
            let (lookup, member) = here
                .iter()
                .find(|(roster, ..)| *roster == name)
                .map_or_else(
                    || (name.clone(), String::new()),
                    |(_, mine, member)| (mine.clone(), member.clone()),
                );
            let fleet = fleet.clone();
            Box::pin(async move {
                let normal = hosts::normalize(&lookup).map_err(|e| anyhow::anyhow!(e))?;
                let places = crate::ways::candidates(&fleet, &member, &normal, false)
                    .await
                    .map_err(|e| anyhow::anyhow!(e))?;
                let addr: SocketAddr = places[0].addr;
                Ok(Target { name, addr })
            })
        })
    }

    /// Takes a newer roster from the fleet's computers before a change:
    /// another admin device may have changed it, and a
    /// change signs the next version of this device's copy.
    /// At most eight seconds ([`pace_cli::catch_up`]).
    pub(crate) fn catch_up(&self) {
        runtime().block_on(pace_cli::catch_up(&self.paths(), self.resolver()));
    }

    /// Passes the roster on to every computer, and says which missed it.
    pub(crate) fn spread(&self, skip: Option<pace_network::Fingerprint>) -> Vec<String> {
        let paths = self.paths();
        let resolver = self.resolver();
        runtime()
            .block_on(pace_cli::sync_hosts(&paths, skip, resolver))
            .map(|reports| {
                reports
                    .into_iter()
                    .filter(|r| r.result.is_err())
                    .map(|r| r.name)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The outcome of a change, with who missed it.
    pub(crate) fn done(
        &self,
        title: impl Into<String>,
        detail: impl Into<String>,
        missed: Vec<String>,
    ) -> Done {
        let detail = detail.into();
        let detail = if missed.is_empty() {
            detail
        } else {
            format!(
                "{detail} {} didn't answer, so {} the change the next time one of your devices \
                 connects.",
                pace_cli::wake::and_list(&missed),
                if missed.len() == 1 {
                    "it learns"
                } else {
                    "they learn"
                }
            )
        };
        Done {
            title: title.into(),
            detail: detail.trim().to_owned(),
            missed,
        }
    }

    /// Hands a machine taken out of the fleet the roster that says so,
    /// through its host. Best effort.
    pub(crate) fn tell_removed(&self, member: &Member) -> bool {
        let (Some(host), Some(address)) = (member.host, member.address.clone()) else {
            return false;
        };
        let paths = self.paths();
        let resolver = self.resolver();
        runtime()
            .block_on(pace_cli::tell_removed(&paths, host, &address, resolver))
            .is_ok()
    }
}

#[uniffi::export]
impl Device {
    /// Where the app keeps the fleet's root key.
    /// A root key kept for no fleet (the app was deleted and installed
    /// again: the Keychain outlives the app's folder) is deleted.
    pub fn set_root_store(&self, store: Arc<dyn RootKeyStore>) {
        // Only when the fleet's files say plainly there is no fleet: a
        // file that cannot be read just now is no reason to delete what may
        // be the fleet's only root key.
        match self.fleet_dir().load() {
            Ok(None) if store.holds() => {
                tracing::info!("a root key was kept for no fleet: deleted");
                store.delete();
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("the fleet's files could not be read ({e}): any root key kept")
            }
        }
        *self.root_store.locked() = Some(store);
    }

    /// The fleet as an admin device sees it. Asks the person nothing.
    pub fn managed_fleet(&self) -> Option<ManagedFleet> {
        // Joining as an admin device: the key is on its way into the
        // store, not gone.
        if self.joining() {
            return None;
        }
        let paths = self.paths();
        let fleet = self.fleet_dir().load().ok().flatten()?;
        let own = self.own_keys();
        let mine = |m: &Member| m.keys().iter().any(|k| own.contains(k));
        let named = fleet.roster.members.iter().any(|m| mine(m) && m.admin);
        let holds = paths.holds_root_key();
        let replaced_key = paths.holds_replaced_root_key();
        // A key the fleet no longer takes only waits to be stolen.
        paths.forget_replaced_root_key();
        let way = pace_cli::recovery::WayBack::of(&fleet);
        let mut members: Vec<FleetMember> = fleet
            .roster
            .members
            .iter()
            .map(|m| FleetMember {
                name: m.name.clone(),
                label: m.shown().to_owned(),
                computer: m.host.is_some(),
                views: m.viewer.is_some(),
                admin: m.admin,
                this_device: mine(m),
                address: m.address.clone(),
                added: m.added,
            })
            .collect();
        members.sort_by_key(|m| m.name.to_ascii_lowercase());
        Some(ManagedFleet {
            // A desktop's first device holds the key the moment it makes
            // the fleet, whatever the list calls it.
            manages: holds && (named || self.desk.is_some()),
            // A key still being handed over (the person is answering the
            // system's prompt) is on its way, not gone.
            lost_key: named
                && !holds
                && !replaced_key
                && pace_cli::key_offered_here(&paths).is_none(),
            replaced_key,
            way_back: WayBack {
                code: way.code,
                managers: way.managers as u32,
            },
            members,
            roster_version: fleet.roster.version,
        })
    }
}

/// Reads a join code as typed or scanned: the code, written as it is
/// shown, or why it is not one.
pub fn parse_join_code(text: String) -> Result<String, ClientError> {
    JoinCode::parse(&text)
        .map(|c| c.to_string())
        .map_err(|e| failed(e.to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A Keychain that keeps whatever it is given.
    pub(crate) struct Fixed(pub(crate) Mutex<Option<Vec<u8>>>);
    impl RootKeyStore for Fixed {
        fn load(&self, _to: String, _fresh_auth: bool) -> Result<Option<Vec<u8>>, ClientError> {
            Ok(self.0.locked().clone())
        }
        fn save(&self, pkcs8: Vec<u8>) -> Result<(), ClientError> {
            *self.0.locked() = Some(pkcs8);
            Ok(())
        }
        fn holds(&self) -> bool {
            self.0.locked().is_some()
        }
        fn delete(&self) {
            *self.0.locked() = None;
        }
        fn forget(&self) {}
        fn ready(&self) -> Result<(), ClientError> {
            Ok(())
        }
    }

    fn create(device: &Device) {
        let paths = device.paths();
        pace_cli::init_at(&paths, Some("phone".into()), None).unwrap();
    }

    /// A phone that was an admin device, kept as a member when the root key
    /// is replaced on another device: the key it keeps is no longer the
    /// fleet's, so it manages nothing, says so, and the dead key leaves
    /// the Keychain. A key kept for the fleet it is in counts again.
    #[test]
    fn a_kept_key_that_is_not_the_fleets_does_not_manage_it() {
        use pace_network::recovery::RecoveryCode;
        let dir = std::env::temp_dir().join(format!("pace-client-replaced-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let device = Device::open(dir.join("phone").to_string_lossy().into_owned()).unwrap();
        let store = Arc::new(Fixed(Mutex::new(None)));
        device.set_root_store(store.clone());
        create(&device);
        let phone = device.paths();
        let code = RecoveryCode::from_secret([7; 18]);
        pace_cli::recovery::set_code(&phone, &code).unwrap();
        assert!(phone.holds_root_key() && !phone.holds_replaced_root_key());

        // A laptop, also an admin device, replaces the key with the
        // code, keeping the phone as a member.
        let laptop = pace_cli::Paths::new(Some(dir.join("laptop"))).unwrap();
        let fleet = phone.fleet().unwrap();
        laptop.fleet.create(&fleet.root, &fleet.signed).unwrap();
        laptop
            .fleet
            .save_root_key(&phone.root_key("test").unwrap())
            .unwrap();
        let rotated =
            pace_cli::recovery::rotate(&laptop, &code, &RecoveryCode::generate().unwrap(), &[])
                .unwrap();
        phone.fleet.adopt(&rotated.fleet.signed).unwrap();

        // The phone still has the old key in its Keychain: not the fleet's.
        assert!(store.holds());
        assert!(!phone.holds_root_key());
        let managed = device.managed_fleet().unwrap();
        assert!(managed.replaced_key && !managed.manages && !managed.lost_key);
        // Looking deleted the dead key; the phone still says it managed.
        assert!(!store.holds());
        assert!(device.managed_fleet().unwrap().replaced_key);
        assert!(phone.root_key("test").is_err());

        // Made an admin device again: the fleet's key, kept, counts.
        phone
            .save_root_key(&laptop.root_key("test").unwrap())
            .unwrap();
        assert!(phone.holds_root_key() && !phone.holds_replaced_root_key());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A phone that holds no root key signs nothing, and a key the store
    /// hands back for another fleet signs nothing either: what the phone
    /// signs is always with its own fleet's key. And the key is deleted
    /// only when there is plainly no fleet, never on a read error.
    #[test]
    fn the_phone_signs_only_with_its_own_fleets_key() {
        let dir = std::env::temp_dir().join(format!("pace-client-sign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let device = Device::open(dir.to_string_lossy().into_owned()).unwrap();
        let store = Arc::new(Fixed(Mutex::new(None)));
        device.set_root_store(store.clone());
        // No fleet: nothing to manage, nothing signed.
        assert!(device.managed_fleet().is_none());
        create(&device);
        let fleet = device.managed_fleet().unwrap();
        assert!(fleet.manages && !fleet.lost_key);
        assert!(!fleet.way_back.code && fleet.way_back.managers == 1);
        // The key kept is the fleet's: a change is signed.
        let sign = || pace_cli::resign(&device.paths(), "change the fleet", |_| Ok(()));
        sign().unwrap();
        // Another fleet's key in the store: refused, nothing signed.
        let other = pace_network::fleet::RootKey::generate().unwrap();
        store.save(other.pkcs8().to_vec()).unwrap();
        let version = device.managed_fleet().unwrap().roster_version;
        assert!(sign().is_err());
        // No key at all (a phone restored from a backup): named an admin device, holding nothing, signing nothing.
        store.delete();
        let fleet = device.managed_fleet().unwrap();
        assert!(!fleet.manages && fleet.lost_key);
        assert_eq!(fleet.roster_version, version);
        assert!(sign().is_err());

        // The fleet's files unreadable for a moment: the key is kept, for
        // it may be the fleet's only one. Only no fleet at all lets it go.
        store.save(other.pkcs8().to_vec()).unwrap();
        let roster = dir.join("fleet").join("roster.json");
        let kept = std::fs::read(&roster).unwrap();
        std::fs::write(&roster, b"{ not a roster").unwrap();
        assert!(device.fleet_dir().load().is_err());
        device.set_root_store(store.clone());
        assert!(store.holds());
        std::fs::write(&roster, kept).unwrap();
        std::fs::remove_dir_all(dir.join("fleet")).unwrap();
        device.set_root_store(store.clone());
        assert!(!store.holds());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
