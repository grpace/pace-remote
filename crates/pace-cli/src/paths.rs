//! Where this device keeps its keys and its fleet's files, and the root
//! key's place when it is not among them.

use super::*;

/// Where a device keeps the fleet's root key when not in the fleet's
/// folder: the phone's Keychain, for one. `load` may ask the person (Face
/// ID); `holds` must not.
pub trait RootStore: Send + Sync {
    /// The key, as PKCS#8 DER, or `None` when there is none. `to` is the
    /// change it is read for, which the store's question to the person
    /// says: it reads after "to", as in "remove studio from your fleet".
    /// When `fresh_auth` is true, the store MUST ask the person afresh and
    /// never reuse an unlocked admin session (for destructive or high-impact
    /// changes like removing a device or changing admin devices).
    fn load(&self, to: &str, fresh_auth: bool) -> anyhow::Result<Option<Vec<u8>>>;
    /// Keeps the key, given as PKCS#8 DER, in place of any kept before.
    fn save(&self, pkcs8: &[u8]) -> anyhow::Result<()>;
    /// Whether a key is kept, without reading it.
    fn holds(&self) -> bool;
    /// Forgets the key. Nothing is said when there was none.
    fn delete(&self);
    /// One use of the key is over: a store that asked the person for it
    /// (a phone's Face ID) asks again next time.
    fn done(&self) {}
}

/// A [`RootStore`] in [`Paths`].
#[derive(Clone)]
pub struct RootStoreRef(pub Arc<dyn RootStore>);

impl std::fmt::Debug for RootStoreRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RootStore")
    }
}

/// How a device keeps its fleet's root key: where, and what asks for the
/// person before it signs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RootKeyStanding {
    /// Where the key is kept.
    pub kept: pace_network::Store,
    /// What asks for the person before the key signs.
    pub presence: pace_network::keystore::Presence,
}

impl RootKeyStanding {
    /// Whether the key signs for any program running as its owner.
    pub fn unasked(&self) -> bool {
        self.presence == pace_network::keystore::Presence::Unasked
    }

    /// What a person at a terminal runs about it, when anything: `pace
    /// admin protect`. The app offers the same as Protect the Fleet Key.
    pub fn command(&self) -> Option<&'static str> {
        self.unasked()
            .then_some("Run `pace admin protect` to keep it behind a passphrase.")
    }

    /// The whole of it in a sentence or two, as `pace status` and the
    /// app say it. A terminal adds [`Self::command`].
    pub fn says(&self) -> String {
        use pace_network::keystore::Presence;
        let kept = self.kept.says();
        match self.presence {
            Presence::System(_) => format!(
                "The fleet key is kept {kept}: the Mac asks for Touch ID or your password before \
                 each change this device signs, and says which change."
            ),
            Presence::Passphrase => format!(
                "The fleet key is encrypted with your passphrase, which is asked for before each \
                 change this device signs (kept {kept}).{}",
                // On a Mac, why Touch ID does not ask instead.
                match pace_network::keystore::why_no_system_asks() {
                    Some(why) => format!(" Touch ID doesn't ask instead, because {why}."),
                    None => String::new(),
                }
            ),
            Presence::Unasked => format!(
                "The fleet key signs without asking you (kept {kept}): anything running as you on \
                 this device, an AI agent included, can add a device to your fleet or remove one. \
                 Choose Protect the Fleet Key and set a passphrase to stop that."
            ),
        }
    }
}

/// Puts this device's root key behind its person afresh: a store that
/// asks for them and is tied to this program where the system has one, or
/// a passphrase they choose now. Asks for the key as it is kept today
/// first.
pub fn protect(paths: &Paths) -> anyhow::Result<RootKeyStanding> {
    anyhow::ensure!(
        paths.root_store.is_none(),
        "this device keeps the fleet key in its Keychain, which already asks for you"
    );
    anyhow::ensure!(
        paths.fleet.has_root_key(),
        "this device doesn't manage a fleet, so it keeps no fleet key to protect"
    );
    paths.fleet.protect_root_key()?;
    paths.done_with_root_key();
    paths
        .root_key_standing()
        .context("the key was kept, and can't be found again")
}

/// Where this machine keeps what the fleet needs.
#[derive(Debug, Clone)]
pub struct Paths {
    /// The fleet's folder: the roster and what goes with it.
    pub fleet: FleetDir,
    /// This machine's key as a device that opens computers.
    pub viewer_key: PathBuf,
    /// This machine's key as a computer that is opened.
    pub host_key: PathBuf,
    /// The directory given with `--data-dir`, if any: other programs
    /// started for this machine (`pace-viewer`, `pace-host`) are pointed
    /// at the same places.
    pub data_dir: Option<PathBuf>,
    /// Where the root key is kept instead of `fleet/root-key.pem` (the
    /// phone's Keychain).
    pub root_store: Option<RootStoreRef>,
    /// Tailscale's local API can be asked here, to check that a machine
    /// joining is one of the owner's own devices. Not on a phone: there an
    /// join code is the whole check
    /// (docs/security.md).
    pub tailscale: bool,
}

impl Paths {
    /// The places under `data_dir`, or with `None` this user's own data
    /// folders.
    pub fn new(data_dir: Option<PathBuf>) -> anyhow::Result<Self> {
        Ok(match data_dir {
            Some(dir) => Self {
                fleet: FleetDir::new(dir.join("fleet")),
                viewer_key: dir.join("viewer").join("device-key.pem"),
                host_key: dir.join("host").join("device-key.pem"),
                data_dir: Some(dir),
                root_store: None,
                tailscale: true,
            },
            // The same places pace-viewer and pace-host use by default.
            None => {
                let root = pace_network::standin::data_root()?;
                // A host installed as a Windows service keeps its key in
                // the machine's folder.
                let host = match pace_network::machine::dir() {
                    Some(machine) => machine.join("host"),
                    None => root.join("host"),
                };
                Self {
                    fleet: FleetDir::new(FleetDir::default_path()?),
                    viewer_key: root.join("viewer").join("device-key.pem"),
                    host_key: host.join("device-key.pem"),
                    data_dir: None,
                    root_store: None,
                    tailscale: true,
                }
            }
        })
    }

    /// The folder beside the fleet's, where this device keeps what it read
    /// of the hosts' audit logs: this user's own data folder instead when
    /// the fleet is in the Windows service's machine-wide folder, where
    /// this user may not make folders.
    pub fn beside_fleet(&self) -> PathBuf {
        let parent = self.fleet.path().parent();
        if let (Some(parent), Some(machine)) = (parent, pace_network::machine::dir())
            && parent == machine
            && let Ok(root) = pace_network::standin::data_root()
        {
            return root;
        }
        parent.map(Path::to_path_buf).unwrap_or_default()
    }

    /// This device's tailnet folder: which Tailscale it uses, and the
    /// built-in node's identity (`pace_network::tailnet`).
    ///
    /// For an administrator on a computer whose host is a system service,
    /// the service's own: `sudo pace tailnet` changes the node it holds.
    pub fn tailnet_home(&self) -> PathBuf {
        if self.data_dir.is_none()
            && let Some(home) = pace_network::machine::admin_tailnet()
        {
            return home;
        }
        self.beside_fleet().join("tailnet")
    }

    /// The `--data-dir` and `--fleet-dir` arguments that point `pace-viewer`
    /// or `pace-host` at this machine's directories, or none when they use
    /// their defaults.
    pub fn program_args(&self, key: &Path) -> Vec<std::ffi::OsString> {
        match &self.data_dir {
            None => Vec::new(),
            Some(_) => vec![
                "--data-dir".into(),
                key.parent().unwrap_or(Path::new(".")).into(),
                "--fleet-dir".into(),
                self.fleet.path().into(),
            ],
        }
    }

    /// This machine's viewing key, made on first use.
    pub fn viewer(&self) -> anyhow::Result<Identity> {
        Ok(Identity::load_or_create(&self.viewer_key)?)
    }

    /// This computer's system service (Linux and macOS), when its host is
    /// one and these are the default folders: the service then holds the
    /// host's key where no program of the user's can read it.
    pub fn system_service(&self) -> Option<pace_network::machine::SystemService> {
        match self.data_dir {
            None => pace_network::machine::system_service(),
            Some(_) => None,
        }
    }

    /// The fingerprint of this machine's host key, if it has ever run a
    /// host: read from the key, or, when a system service holds the key,
    /// from the record its install left.
    pub fn host_fingerprint(&self) -> anyhow::Result<Option<Fingerprint>> {
        if let Some(service) = self.system_service() {
            let fleet = self.fleet.load().ok().flatten();
            return Ok(service
                .key_now(fleet.as_ref().map(|f| &f.roster))
                .parse()
                .ok());
        }
        // Read from the key's public half: nothing is asked of the
        // store the key is kept in.
        Ok(Identity::fingerprint_at(&self.host_key))
    }

    /// Whether an admin device made this computer host only: the fleet's
    /// devices open it, and it opens none of them.
    pub fn host_only(&self) -> bool {
        self.fleet.load().ok().flatten().is_some_and(|fleet| {
            fleet.host_only(
                Identity::fingerprint_at(&self.viewer_key),
                self.host_fingerprint().ok().flatten(),
            )
        })
    }

    /// Refuses what would open or wake another computer from one that is
    /// host only. Every computer refuses it too; this says why at once.
    pub fn may_open_others(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.host_only(), "{}", exchange::HOST_ONLY_REASON);
        Ok(())
    }

    /// The loopback-only QUIC address of this computer's running host when
    /// `target_host` is this computer itself, so local management (Invite a
    /// Guest, Recent Activity) never has to hairpin over Tailscale or LAN.
    pub fn local_host_addr(&self, target_host: &Fingerprint) -> Option<std::net::SocketAddr> {
        if self.host_fingerprint().ok().flatten() != Some(*target_host) {
            return None;
        }
        let read_addr = |text: &str| -> Option<std::net::SocketAddr> {
            let addr: std::net::SocketAddr = text.trim().parse().ok()?;
            addr.ip().is_loopback().then_some(addr)
        };
        if let Some(dir) = self.host_key.parent() {
            for candidate in [
                dir.join("local.addr"),
                pace_network::machine::service_dir(dir).join("local.addr"),
            ] {
                if let Ok(text) = std::fs::read_to_string(candidate)
                    && let Some(addr) = read_addr(&text)
                {
                    return Some(addr);
                }
            }
        }
        #[cfg(unix)]
        if self.system_service().is_some() {
            let status_path =
                pace_network::machine::system_service_door().with_file_name("status.json");
            if let Ok(bytes) = std::fs::read(status_path)
                && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes)
                && let Some(text) = val.get("local_addr").and_then(serde_json::Value::as_str)
                && let Some(addr) = read_addr(text)
            {
                return Some(addr);
            }
        }
        None
    }

    /// The key this computer's host answers with, to sign it into a
    /// fleet: made if it has none. A system service holds its own, and
    /// which fleet it is in is an administrator's to change, so this asks
    /// for that approval ([`Self::service_vouch`]).
    pub fn host_key_for_change(&self) -> anyhow::Result<Fingerprint> {
        if self.system_service().is_some() {
            let vouch = self.service_vouch(&self.viewer()?.fingerprint())?;
            return pace_network::rekey::vouched_key(&vouch)
                .context("the system service's approval names no key");
        }
        Ok(Identity::load_or_create_for(&self.host_key, pace_network::KeyUse::Host)?.fingerprint())
    }

    /// The system service's word that `viewer` may pair this computer into
    /// a fleet: one an administrator gave in the last few minutes, or a new
    /// one, for which the system asks for an administrator's approval.
    pub fn service_vouch(
        &self,
        viewer: &Fingerprint,
    ) -> anyhow::Result<pace_protocol::control::HostVouch> {
        let file = pace_network::machine::vouch_file()
            .context("this computer doesn't share through a system service")?;
        // With a minute left for the pairing it is needed for.
        let held = || {
            let vouch: pace_protocol::control::HostVouch =
                serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
            pace_network::rekey::check_vouch(&vouch, viewer, now_secs() + 60)?;
            Some(vouch)
        };
        if let Some(vouch) = held() {
            return Ok(vouch);
        }
        let key = viewer.to_string();
        if !pace_network::standin::only() {
            let _ = pace_update::elevate::command(
                &engine_program("pace-host"),
                &["service", "allow-join", "--viewer", &key],
            )
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
            if let Some(vouch) = held() {
                return Ok(vouch);
            }
        }
        bail!(
            "this computer shares through a system service, so changing its fleet takes an \
             administrator's approval, and none was given. {}, then try again",
            if cfg!(windows) {
                format!(
                    "From an administrator's prompt, run `pace-host service allow-join \
                     --viewer {key}`"
                )
            } else {
                format!("Run `sudo pace-host service allow-join --viewer {key}`")
            }
        )
    }

    /// This machine's host key, if it has ever run a host.
    pub fn host(&self) -> anyhow::Result<Option<Identity>> {
        Ok(Identity::load_for(
            &self.host_key,
            pace_network::KeyUse::Host,
        )?)
    }

    /// The fleet this machine is in. An error that says how to make or join
    /// one when it is in none.
    pub fn fleet(&self) -> anyhow::Result<Fleet> {
        if let Some(fleet) = self.fleet.load()? {
            return Ok(fleet);
        }
        anyhow::bail!(
            "this device isn't in a fleet. Create one with `pace create`, or join one with \
             `pace join`"
        )
    }

    /// A phone's places: its device key and fleet in the app's folder
    /// `dir`, the root key in `store`, and no Tailscale to ask.
    pub fn for_phone(dir: &Path, store: Arc<dyn RootStore>) -> Self {
        Self {
            fleet: FleetDir::new(dir.join("fleet")),
            viewer_key: dir.join("device-key.pem"),
            host_key: dir.join("host").join("device-key.pem"),
            data_dir: None,
            root_store: Some(RootStoreRef(store)),
            tailscale: false,
        }
    }

    /// Whether this device keeps the root key of its fleet, without
    /// reading it (so without asking the person). A key kept that is not
    /// the fleet's (the recovery code named another while this device was
    /// away) does not count: it signs nothing the fleet takes.
    pub fn holds_root_key(&self) -> bool {
        match &self.root_store {
            Some(store) => {
                store.0.holds()
                    && self.fleet.load().ok().flatten().is_some_and(|fleet| {
                        self.fleet
                            .kept_root()
                            .is_some_and(|kept| kept == fleet.root)
                    })
            }
            None => self.fleet.has_root_key(),
        }
    }

    /// Whether this device was an admin device under a root key it has since
    /// replaced: the device that replaced it can make this one an admin device
    /// again, and until then it manages nothing. Stays true on a phone
    /// after the dead key is deleted ([`Self::forget_replaced_root_key`]),
    /// until a new key is kept or the fleet is left.
    pub fn holds_replaced_root_key(&self) -> bool {
        match &self.root_store {
            Some(_) => match (self.fleet.kept_root(), self.fleet.load().ok().flatten()) {
                (Some(kept), Some(fleet)) => kept != fleet.root,
                _ => false,
            },
            None => self.fleet.holds_replaced_key(),
        }
    }

    /// Deletes a replaced root key from a store that keeps it apart (a
    /// phone's Keychain): it signs nothing the fleet takes, so keeping it
    /// only leaves a key to steal. Whether this device was an admin device
    /// is still said ([`Self::holds_replaced_root_key`]).
    pub fn forget_replaced_root_key(&self) {
        if let Some(store) = &self.root_store
            && self.holds_replaced_root_key()
            && store.0.holds()
        {
            store.0.delete();
        }
    }

    /// One use of the root key is over: a store that asked the person for
    /// it asks again next time. Nothing for a key that signs unasked.
    pub fn done_with_root_key(&self) {
        match &self.root_store {
            Some(store) => store.0.done(),
            None => pace_network::keystore::done(),
        }
    }

    /// How this device keeps its fleet's root key and what asks for the
    /// person before it signs, read without opening the key. `None` on a
    /// device that keeps none, and on a phone, whose app keeps it.
    pub fn root_key_standing(&self) -> Option<RootKeyStanding> {
        if self.root_store.is_some() || !self.fleet.has_root_key() {
            return None;
        }
        Some(RootKeyStanding {
            kept: self.fleet.root_key_kept()?,
            presence: self.fleet.root_key_presence()?,
        })
    }

    /// Deletes the root key kept here: from the phone's Keychain, or the
    /// fleet folder's file.
    pub fn delete_root_key(&self) -> anyhow::Result<()> {
        match &self.root_store {
            Some(store) => {
                store.0.delete();
                Ok(())
            }
            None => Ok(self.fleet.delete_root_key()?),
        }
    }

    /// Gets this program ready to keep a root key it is about to fetch
    /// behind its person: nothing on a phone (its Keychain asks), and on
    /// a computer the question of how, asked now where it is this
    /// program's to ask (`pace_network::keystore::prepare_root`). A program
    /// that can ask nobody is refused here, before any key moves.
    pub fn prepare_to_take_root_key(&self) -> anyhow::Result<()> {
        use pace_network::{fleet::FleetError, keystore::KeyError};
        match &self.root_store {
            Some(_) => Ok(()),
            None => match self.fleet.prepare_to_take_root_key() {
                Err(FleetError::Key(KeyError::Unasked)) => bail!(
                    "this program can't ask you how the key is to be protected on this device, so \
                     it left the key where it is. Open Pace Remote here, or run `pace status \
                     --sync` here in a terminal: either asks you, then takes the key. If the \
                     offer has ended by then, make it again from an admin device (Make Admin in \
                     the app, or `pace admin add`)"
                ),
                other => Ok(other?),
            },
        }
    }

    /// Keeps a root key an admin device offered this one and this device
    /// fetched ([`settle_root_key`]): as [`Self::save_root_key`], but a
    /// program that cannot ask the person how to protect the key keeps
    /// nothing.
    pub fn take_root_key(&self, key: &RootKey) -> anyhow::Result<()> {
        match &self.root_store {
            Some(_) => self.save_root_key(key),
            None => Ok(self.fleet.receive_root_key(key)?),
        }
    }

    /// Keeps `key` as this device's root key: it must be its fleet's.
    pub fn save_root_key(&self, key: &RootKey) -> anyhow::Result<()> {
        match &self.root_store {
            Some(store) => {
                let fleet = self.fleet()?;
                anyhow::ensure!(
                    key.public() == fleet.root,
                    "that fleet key isn't this fleet's"
                );
                // Noted first: while the note names an older key, a key
                // found in the store is taken for a replaced one and may be
                // deleted ([`Self::forget_replaced_root_key`]), which must
                // never meet this new one.
                self.fleet.note_kept_root(&fleet.root)?;
                store.0.save(key.pkcs8())
            }
            None => Ok(self.fleet.save_root_key(key)?),
        }
    }

    /// The fleet's root key, if it can be had without a question to the
    /// person: for what this device does by itself (noting its own
    /// address in the roster, signing in what two admin devices signed
    /// apart). `None` when the key would ask, always on a phone, and on a
    /// device that keeps none.
    pub fn root_key_unasked(&self) -> anyhow::Result<Option<RootKey>> {
        if self.root_store.is_some() || self.fleet.holds_replaced_key() {
            return Ok(None);
        }
        Ok(self.fleet.root_key_unasked()?)
    }

    /// The fleet's root key, for signing the change `to`. An error when
    /// this is not an admin device. Asks the person, where the key is kept
    /// behind them, and tells them `to`: it reads after "to", as in "remove
    /// studio from your fleet". Their answer covers that change only unless
    /// an Admin Unlock session is active for routine operations.
    pub fn root_key(&self, to: &str) -> anyhow::Result<RootKey> {
        self.root_key_with_impact(to, pace_network::keystore::KeyImpact::Routine)
    }

    /// Like [`Self::root_key`], but for high-impact or destructive changes
    /// (removing a device, changing admin devices, rotating or protecting the
    /// fleet key, approving a host's new key). Always demands fresh
    /// authentication and never reuses or starts an Admin Unlock session.
    pub fn root_key_sensitive(&self, to: &str) -> anyhow::Result<RootKey> {
        self.root_key_with_impact(to, pace_network::keystore::KeyImpact::Sensitive)
    }

    /// The fleet's root key with an explicit [`pace_network::keystore::KeyImpact`].
    pub fn root_key_with_impact(
        &self,
        to: &str,
        impact: pace_network::keystore::KeyImpact,
    ) -> anyhow::Result<RootKey> {
        let fresh_auth = impact == pace_network::keystore::KeyImpact::Sensitive;
        if let Some(store) = &self.root_store {
            let fleet = self.fleet()?;
            let key = store
                .0
                .load(&pace_network::keystore::worded(to), fresh_auth)?
                .context(
                    "this device isn't an admin device, so it can't make this change. Make it on \
                     an admin device, or have that device hand this one the fleet key (Make \
                     Admin, `pace admin add`)",
                )
                .and_then(|der| Ok(RootKey::from_pkcs8(&der)?))?;
            anyhow::ensure!(
                key.public() == fleet.root,
                "this device was an admin device under a fleet key that has been replaced: the \
                 fleet's recovery code named a new one. An admin device can hand this one the new \
                 key (Make Admin)"
            );
            return Ok(key);
        }
        if self.fleet.holds_replaced_key() {
            bail!(
                "this device was an admin device under a fleet key that has been replaced: the \
                 fleet's recovery code named a new one. The device that replaced it can hand this \
                 one the new key (`pace admin add`)"
            );
        }
        self.fleet.root_key_with_impact(to, impact)?.context(
            "this device isn't an admin device of its fleet: only a device holding the fleet key can \
             change the fleet's list. Run this on an admin device, or promote this one with \
             `pace admin add` from an admin device",
        )
    }
}
