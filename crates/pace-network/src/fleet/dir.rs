//! The fleet's folder on this device: the rosters it holds, the root key
//! when this device is an admin, and what it noted of removals.

use super::*;

/// A removal this machine learned of, kept in `removals.json`: written
/// when it takes a roster that removes keys the one before did not.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct RemovalNote {
    pub(super) key: Fingerprint,
    /// The name of the member that held the key, in the roster before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<String>,
    /// The roster version that removed it.
    pub(super) version: u64,
    /// When this machine took that roster, in Unix seconds.
    pub(super) learned: u64,
    /// The root key's statement said it was replaced.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) replaced: bool,
    /// Which of the machine's keys this was, in the roster before: for
    /// bringing the machine back with the recovery code
    /// ([`Roster::restore`]), which needs to know where each key went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) role: Option<Role>,
    /// Where its host was reached, in the roster before, so a machine
    /// brought back can be reached again without being asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) address: Option<String>,
    /// It was left out by a take-over with the recovery code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) taken_over: Option<TakenOver>,
}

/// The file that keeps [`FleetDir::ssh_shared`].
const SSH_SHARED: &str = "ssh-shared.json";

type RosterHook = Box<dyn Fn(&FleetDir) + Send + Sync>;

static ROSTER_HOOK: std::sync::OnceLock<RosterHook> = std::sync::OnceLock::new();

/// Has this process run `hook` each time it takes a roster (it starts a
/// fleet, or adopts a newer roster) or a computer says something new of its
/// SSH ([`FleetDir::ssh_shared`]), after the files are written: how
/// what follows the roster outside the fleet's folder (this device's
/// SSH client settings) stays current without a command. Set once; a
/// second call is ignored. The hook must not fail the write, so it
/// returns nothing.
pub fn on_roster_written(hook: impl Fn(&FleetDir) + Send + Sync + 'static) {
    let _ = ROSTER_HOOK.set(Box::new(hook));
}

/// Where a machine keeps its fleet. Shared by its host and its viewer.
#[derive(Debug, Clone)]
pub struct FleetDir {
    dir: PathBuf,
}

impl FleetDir {
    /// The fleet's folder at `dir`, whether or not it exists yet.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The default: `fleet` in the folder every program keeps its data in
    /// ([`crate::standin::data_root`], which says when that is refused:
    /// the local data directory, never the roaming one, so the root key is
    /// not copied to every machine a Windows user signs in to). On a
    /// Windows computer whose host is a service, the machine-wide folder
    /// instead ([`crate::machine`]), which the service reads too.
    pub fn default_path() -> Result<PathBuf, crate::standin::Refused> {
        let own = crate::standin::data_root()?;
        Ok(match crate::machine::dir() {
            Some(machine) => machine.join("fleet"),
            None => own.join("fleet"),
        })
    }

    /// Where it is.
    pub fn path(&self) -> &Path {
        &self.dir
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn io_err(path: &Path) -> impl FnOnce(io::Error) -> FleetError + '_ {
        move |source| FleetError::Io {
            path: path.display().to_string(),
            source,
        }
    }

    pub(crate) fn read(&self, name: &str) -> Result<Option<String>, FleetError> {
        let path = self.file(name);
        match fs::read_to_string(&path) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Self::io_err(&path)(e)),
        }
    }

    /// Replaces a file whole: written beside it, then renamed over it, so
    /// a reader never sees half of it. The file beside it is this
    /// write's own: an app with several sessions open takes a newer
    /// roster from each at once, and two writes sharing one would have
    /// the second rename find it gone.
    pub(crate) fn write(&self, name: &str, text: &str) -> Result<(), FleetError> {
        static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fs::create_dir_all(&self.dir).map_err(Self::io_err(&self.dir))?;
        let path = self.file(name);
        let temp = self.file(&format!(
            ".{name}.{}.{}.tmp",
            std::process::id(),
            WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::write(&temp, text).map_err(Self::io_err(&temp))?;
        let renamed = fs::rename(&temp, &path).map_err(Self::io_err(&path));
        watched::written();
        renamed
    }

    /// The fleet this device is in, its roster checked against the root
    /// key it holds. `None` outside a fleet.
    pub fn load(&self) -> Result<Option<Fleet>, FleetError> {
        #[cfg(windows)]
        self.follow_pinned();
        self.load_here()
    }

    /// On a Windows computer whose host is a service, the owner's programs
    /// take a newer roster the service holds (one another device brought
    /// it), as any device takes a roster its root key signed. Never in a
    /// process with an administrator's rights, which does not write in a
    /// folder the owner can change.
    #[cfg(windows)]
    fn follow_pinned(&self) {
        let Some(machine) = crate::machine::dir() else {
            return;
        };
        if self.dir != machine.join("fleet") || crate::winacl::elevated() {
            return;
        }
        let pinned = machine
            .join(crate::machine::SERVICE)
            .join(crate::machine::PINNED);
        let Ok(theirs) = fs::read_to_string(pinned.join("roster.json")) else {
            return;
        };
        // With any it holds beside it, signed apart by another admin device.
        let rivals: Vec<String> = fs::read_to_string(pinned.join("rivals.json"))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let held = self.read("roster.json").ok().flatten();
        let kept = self.rivals();
        for document in std::iter::once(theirs).chain(rivals) {
            if held.as_ref() != Some(&document) && !kept.contains(&document) {
                let _ = self.adopt(&document);
            }
        }
    }

    fn load_here(&self) -> Result<Option<Fleet>, FleetError> {
        let Some(root) = self.read("root.pub")? else {
            return Ok(None);
        };
        let mut root = RootPublic::from_base64(&root)?;
        let signed = self
            .read("roster.json")?
            .ok_or_else(|| malformed("the fleet has a fleet key but no list"))?;
        let roster = match root.verify(&signed) {
            Ok(roster) => roster,
            Err(e) => {
                // A succession taken ([`Self::adopt`]) writes the roster,
                // then the root key it leads to. Stopped between the two,
                // the roster on disk is the one this device accepted and
                // the key file is one step behind: finish the step.
                let Some((next, roster)) = Self::interrupted(&root, &signed) else {
                    return Err(e);
                };
                self.write("root.pub", &format!("{}\n", next.to_base64()))?;
                root = next;
                roster
            }
        };
        // Names keep their case wherever a message starts with one.
        pace_protocol::text::know_names(roster.members.iter().map(|m| m.name.as_str()));
        let mut heads = vec![Head::new(signed, roster)?];
        for text in self.rivals() {
            if let Ok(rival) = root.verify(&text)
                && let Ok(head) = Head::new(text, rival)
            {
                heads.push(head);
            }
        }
        let heads = settle_heads(heads);
        let rosters: Vec<&Roster> = heads.iter().map(|h| &h.roster).collect();
        let view = merge::merged(&rosters);
        let mut held = heads.into_iter().map(|h| h.signed);
        let signed = held.next().expect("the roster on disk is one of them");
        let mut fleet = Fleet {
            root,
            roster: view,
            signed,
            rivals: held.collect(),
        };
        // A removal this device learned of by the root key's statement,
        // not by a roster: its key counts as removed from now on. The
        // roster itself, and `signed`, stay as the root key signed them.
        for statement in self.statements() {
            if let Ok(st) = fleet.removal_statement(&statement, &statement_key(&statement)) {
                for key in st.keys {
                    if !fleet.roster.is_removed(&key) {
                        fleet.roster.removed.push(key);
                    }
                }
            }
        }
        Ok(Some(fleet))
    }

    /// The roster on disk, when it is what a succession this device took
    /// left there and `root` is the key from before it: its chain is
    /// whole, names `root` on the way, and ends at the key that signed
    /// the roster.
    fn interrupted(root: &RootPublic, signed: &str) -> Option<(RootPublic, Roster)> {
        let claimed = claimed_roster(signed).ok()?;
        let end = crate::recovery::consistent(&claimed.succession).ok()??;
        let on_the_way = claimed
            .succession
            .iter()
            .filter_map(|s| s.claimed().ok())
            .any(|s| s.root == root.to_base64());
        if end == *root || !on_the_way {
            return None;
        }
        let roster = end.verify(signed).ok()?;
        Some((end, roster))
    }

    /// The rosters kept beside `roster.json`, unchecked.
    pub(super) fn rivals(&self) -> Vec<String> {
        self.read("rivals.json")
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn write_rivals(&self, rivals: &[String]) -> Result<(), FleetError> {
        if rivals.is_empty() {
            watched::written();
            return match fs::remove_file(self.file("rivals.json")) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    Err(Self::io_err(&self.file("rivals.json"))(e))
                }
                _ => Ok(()),
            };
        }
        self.write(
            "rivals.json",
            &serde_json::to_string_pretty(rivals).map_err(malformed)?,
        )
    }

    /// Held across a change to the rosters kept here, so that two programs
    /// of this machine taking one each cannot lose either. `None` where the
    /// lock cannot be had: the files stay whole, and a roster missed comes
    /// again at the next exchange.
    fn roster_lock(&self) -> Option<fs::File> {
        fs::create_dir_all(&self.dir).ok()?;
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.file(".roster.lock"))
            .ok()?;
        file.lock().ok()?;
        Some(file)
    }

    pub(super) fn statements(&self) -> Vec<SignedRemoval> {
        self.read("removed.json")
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Takes a host's statement that one of this device's keys (`own`)
    /// was removed, if [`Fleet::removal_statement`] accepts it: keeps it in
    /// `removed.json`, so the key counts as removed from now on, and notes
    /// when this device learned of it under which name.
    pub fn take_removal(
        &self,
        signed: &SignedRemoval,
        own: &[Fingerprint],
    ) -> Result<RemovalStatement, FleetError> {
        let fleet = self
            .load()?
            .ok_or_else(|| malformed("this device isn't in a fleet"))?;
        let claimed = signed.claimed()?;
        let mine = own
            .iter()
            .find(|k| claimed.keys.contains(k))
            .ok_or(FleetError::DoesNotRemove)?;
        let (statement, taken_over) = fleet.removal_checked(signed, mine)?;
        let mut statements = self.statements();
        if !statements.contains(signed) {
            statements.push(signed.clone());
            self.write(
                "removed.json",
                &serde_json::to_string_pretty(&statements).map_err(malformed)?,
            )?;
            let mut notes = self.removal_notes();
            notes.extend(statement.keys.iter().map(|key| {
                RemovalNote {
                    key: *key,
                    name: fleet.roster.member_holding(key).map(|m| m.name.clone()),
                    version: statement.version,
                    learned: crate::exchange::now_secs(),
                    replaced: statement.replaced,
                    role: fleet.roster.role_of(key),
                    address: fleet
                        .roster
                        .member_holding(key)
                        .and_then(|m| m.address.clone()),
                    taken_over: taken_over.clone(),
                }
            }));
            if let Ok(text) = serde_json::to_string_pretty(&notes) {
                let _ = self.write("removals.json", &text);
            }
        }
        Ok(statement)
    }

    /// Starts this device's fleet: the root it will trust from now on, and
    /// a first roster signed by it.
    pub fn create(&self, root: &RootPublic, signed: &str) -> Result<Fleet, FleetError> {
        if let Some(fleet) = self.load()? {
            return Err(FleetError::AlreadyInFleet(fleet.id()));
        }
        let roster = root.verify(signed)?;
        // The chain it carries is pinned from now on, so it must hold
        // together and end at this root key.
        if crate::recovery::consistent(&roster.succession)?.is_some_and(|end| end != *root) {
            return Err(FleetError::OtherRecovery);
        }
        self.write_rivals(&[])?;
        self.write("roster.json", signed)?;
        self.write("root.pub", &format!("{}\n", root.to_base64()))?;
        self.roster_written();
        Ok(Fleet {
            root: root.clone(),
            roster,
            signed: signed.to_owned(),
            rivals: Vec::new(),
        })
    }

    /// Replaces the fleet this folder holds with the one `signed` names,
    /// whichever that is: for a system service an administrator approved
    /// joining another fleet. The caller has decided this roster is the
    /// one; it is checked only against the root key it names.
    pub fn repin(&self, signed: &str) -> Result<Fleet, FleetError> {
        let root = claimed_root(signed)?;
        let roster = root.verify(signed)?;
        if crate::recovery::consistent(&roster.succession)?.is_some_and(|end| end != root) {
            return Err(FleetError::OtherRecovery);
        }
        // Without its root key the folder reads as no fleet: stopped
        // here, nothing of the old fleet is trusted with the new roster.
        for name in [
            "root.pub",
            "removed.json",
            "removals.json",
            "notes.json",
            "rivals.json",
        ] {
            let path = self.file(name);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(Self::io_err(&path)(e)),
            }
        }
        self.write("roster.json", signed)?;
        self.write("root.pub", &format!("{}\n", root.to_base64()))?;
        self.roster_written();
        Ok(Fleet {
            root,
            roster,
            signed: signed.to_owned(),
            rivals: Vec::new(),
        })
    }

    /// Takes a roster signed by this fleet's root that nothing held here
    /// was made from, and notes when it learned of each key it removes,
    /// under the name the key had. What it was made from is let go of; a
    /// roster signed apart from it stays beside it, and the fleet returned
    /// is what they say together. The chain of successions held is never
    /// let go of: every way a roster reaches this device ends here, and
    /// none leaves it with less of the chain than it had.
    pub fn adopt(&self, signed: &str) -> Result<Fleet, FleetError> {
        let lock = self.roster_lock();
        let fleet = self
            .load_here()?
            .ok_or_else(|| malformed("this device isn't in a fleet"))?;
        let Offer {
            roster,
            root,
            rotated,
        } = fleet.check_offer(signed)?;
        let offered = Head::new(signed.to_owned(), roster.clone())?;
        // Everything the key it replaced signed is behind it.
        let held = if rotated { Vec::new() } else { fleet.heads() };
        let every: Vec<String> = held.iter().map(|h| h.signed.clone()).collect();
        // Signed after a roster held here, its clock says, and without
        // part of the chain that roster carries: taken beside it, and
        // worth a line. An admin device restored from an old backup signs
        // so until it next hears from the fleet; so does a copy of the
        // root key in the hands of someone without the recovery code.
        if held
            .iter()
            .any(|h| offered.follows(h) && !offered.covers(h))
        {
            tracing::warn!(
                "roster version {} of fleet {} says it was signed after one this device holds, \
                 and leaves out the recovery code that one carries: kept beside it, and the \
                 code stays. If no device of yours was restored from a backup, a device that \
                 holds the fleet key may be in other hands: `pace recover` takes the fleet back",
                roster.version,
                fleet.id()
            );
        }
        let kept: Vec<Head> = held.into_iter().filter(|h| !offered.covers(h)).collect();
        let heads = settle_heads(kept.into_iter().chain([offered]).collect());
        // Whatever is let go of, the chain of successions is not: what
        // this device holds afterwards begins with what it held before.
        // Each step above keeps that; this is the one place that writes,
        // so it is also where a mistake in any of them stops.
        if !crate::recovery::begins_with(chain_of(&heads), &fleet.roster.succession) {
            return Err(FleetError::Refused(
                "taking it would leave this device with less of the fleet's recovery code \
                 chain than it holds"
                    .into(),
            ));
        }
        let mut heads = heads.into_iter();
        let newest = heads.next().expect("the roster offered, at least");
        let rivals: Vec<String> = heads.map(|h| h.signed).collect();
        // Stopped at any point, nothing is lost: first every roster held
        // stays on record, then the roster, then the key it was signed
        // with (`load` finishes that step), then what is no longer needed.
        if !rotated {
            let during: Vec<String> = every
                .into_iter()
                .chain(rivals.iter().cloned())
                .filter(|text| *text != newest.signed)
                .collect();
            self.write_rivals(&during)?;
        }
        self.write("roster.json", &newest.signed)?;
        if rotated {
            self.write("root.pub", &format!("{}\n", root.to_base64()))?;
        }
        self.write_rivals(&rivals)?;
        let fresh: Vec<RemovalNote> = roster
            .removed
            .iter()
            .filter(|k| !fleet.roster.is_removed(k))
            .map(|k| RemovalNote {
                key: *k,
                name: fleet.roster.member_holding(k).map(|m| m.name.clone()),
                version: roster.version,
                learned: crate::exchange::now_secs(),
                replaced: false,
                role: fleet.roster.role_of(k),
                address: fleet
                    .roster
                    .member_holding(k)
                    .and_then(|m| m.address.clone()),
                taken_over: None,
            })
            .collect();
        if !fresh.is_empty() {
            let mut notes = self.removal_notes();
            notes.extend(fresh);
            // Only a record for people: a failure to write it changes no
            // decision.
            if let Ok(text) = serde_json::to_string_pretty(&notes) {
                let _ = self.write("removals.json", &text);
            }
        }
        // Let go of first: what the hook runs may read the fleet, which on
        // a Windows service's computer can take a roster, through here.
        drop(lock);
        self.roster_written();
        self.load_here()?
            .ok_or_else(|| malformed("this device isn't in a fleet"))
    }

    /// The computers that said their SSH carries many commands on one
    /// connection (`HostServices::ssh_shared`).
    pub fn ssh_shared(&self) -> Vec<Fingerprint> {
        self.read(SSH_SHARED)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Keeps what `host` says of it now. A change runs the hook
    /// [`on_roster_written`] set, as this device's SSH client settings
    /// follow it too.
    pub(crate) fn note_ssh_shared(
        &self,
        host: &Fingerprint,
        shared: bool,
    ) -> Result<(), FleetError> {
        // A sync asks every host at once, each adding itself to the list.
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        {
            let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
            let mut hosts = self.ssh_shared();
            if hosts.contains(host) == shared {
                return Ok(());
            }
            hosts.retain(|h| h != host);
            if shared {
                hosts.push(*host);
            }
            let text = serde_json::to_string(&hosts).unwrap_or_default();
            self.write(SSH_SHARED, &text)?;
        }
        self.roster_written();
        Ok(())
    }

    /// Runs the hook [`on_roster_written`] set, if any.
    fn roster_written(&self) {
        if let Some(hook) = ROSTER_HOOK.get() {
            hook(self);
        }
    }

    fn removal_notes(&self) -> Vec<RemovalNote> {
        self.read("removals.json")
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Where the machine holding `keys` stands in the fleet this directory
    /// holds, with what it recorded of a removal: the name it had, whether
    /// another machine has that name now, and when it learned of it.
    /// `None` outside a fleet.
    pub fn standing(&self, keys: &[Fingerprint]) -> Result<Option<Standing>, FleetError> {
        let Some(fleet) = self.load()? else {
            return Ok(None);
        };
        let mut standing = fleet.standing(keys);
        if let Standing::Removed(removal) = &mut standing {
            let notes = self.removal_notes();
            let note = notes.iter().rev().find(|n| keys.contains(&n.key));
            match note {
                Some(note) => {
                    removal.name = note.name.clone();
                    removal.version = note.version;
                    removal.learned = Some(note.learned);
                    removal.taken_over = note.taken_over.clone();
                }
                None => {
                    removal.learned = fs::metadata(self.file("roster.json"))
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs());
                }
            }
            let stated = note.is_some_and(|n| n.replaced);
            removal.replaced = stated
                || removal.name.as_deref().is_some_and(|name| {
                    fleet
                        .roster
                        .member(name)
                        .is_some_and(|m| !keys.iter().any(|k| m.keys().contains(k)))
                });
        }
        Ok(Some(standing))
    }

    /// The fleet's root key, on an admin device, opened to make the
    /// change `to`. `None` on any other, and on one whose key was
    /// replaced since ([`Self::holds_replaced_key`]): that key signs
    /// nothing the fleet accepts. Reading it opens the store it is kept
    /// in ([`crate::keystore`]), which asks for the person where the key
    /// is kept behind them and tells them `to`, which reads after "to":
    /// "remove studio from your fleet". Their answer covers that change
    /// only. [`Self::has_root_key`] asks nothing.
    pub fn root_key(&self, to: &str) -> Result<Option<RootKey>, FleetError> {
        self.root_key_with_impact(to, crate::keystore::KeyImpact::Routine)
    }

    /// [`Self::root_key`], with an explicit [`crate::keystore::KeyImpact`].
    pub fn root_key_with_impact(
        &self,
        to: &str,
        impact: crate::keystore::KeyImpact,
    ) -> Result<Option<RootKey>, FleetError> {
        if !self.has_root_key() {
            return Ok(None);
        }
        Self::opened(crate::keystore::load_root_with_impact(
            &self.key_path(),
            to,
            impact,
        )?)
    }

    /// The fleet's root key, if it opens without a question to anyone
    /// ([`crate::keystore::load_root_unasked`]): for what this device does
    /// by itself. `None` when it would ask, and on a device that keeps
    /// none.
    pub fn root_key_unasked(&self) -> Result<Option<RootKey>, FleetError> {
        if !self.has_root_key() {
            return Ok(None);
        }
        Self::opened(crate::keystore::load_root_unasked(&self.key_path())?)
    }

    /// Where the root key's file is, or was before the key went to a
    /// store: the note of where it is kept is beside it.
    fn key_path(&self) -> PathBuf {
        self.file("root-key.pem")
    }

    /// The public half of the root key kept here, without opening it.
    fn key_public(&self) -> Option<RootPublic> {
        crate::keystore::public_at(&self.key_path()).map(|point| RootPublic(point.to_vec()))
    }

    /// Whether this device keeps its fleet's root key, without opening
    /// the store the key is in. A device in no fleet yet that keeps a
    /// key counts: it is about to make that key's fleet.
    pub fn has_root_key(&self) -> bool {
        match (self.key_public(), self.load()) {
            (Some(key), Ok(Some(fleet))) => key == fleet.root,
            (Some(_), Ok(None)) => true,
            _ => false,
        }
    }

    /// Where the root key is kept, without opening it: for telling the
    /// person. `None` on a device that keeps none.
    pub fn root_key_kept(&self) -> Option<crate::keystore::Store> {
        crate::keystore::kept_at(&self.key_path())
    }

    fn opened(opened: Option<crate::keystore::Opened>) -> Result<Option<RootKey>, FleetError> {
        let Some(opened) = opened else {
            return Ok(None);
        };
        // The root key is always kept where its holder can read it: it
        // is handed to other admin devices.
        let pkcs8 = opened
            .pkcs8
            .ok_or_else(|| malformed("the fleet key is held where it can't be read"))?;
        RootKey::from_pkcs8(&pkcs8).map(Some)
    }

    /// Notes the public half of the root key this device keeps where this
    /// folder cannot read it (a phone's Keychain), as it is kept: whether
    /// that key is still the fleet's is then known without asking the
    /// person for it ([`Self::kept_root`]).
    pub fn note_kept_root(&self, root: &RootPublic) -> Result<(), FleetError> {
        self.write("kept-root.pub", &format!("{}\n", root.to_base64()))
    }

    /// The public half of the root key kept elsewhere, as last noted;
    /// `None` when none is kept.
    pub fn kept_root(&self) -> Option<RootPublic> {
        let text = self.read("kept-root.pub").ok().flatten()?;
        RootPublic::from_base64(&text).ok()
    }

    /// Whether this device holds a root key the fleet has replaced: it
    /// was an admin device, and is not until another one hands it
    /// the new key (`pace admin add`).
    pub fn holds_replaced_key(&self) -> bool {
        match (self.key_public(), self.load()) {
            (Some(key), Ok(Some(fleet))) => key != fleet.root,
            _ => false,
        }
    }

    /// Keeps the root key where this device's system keeps secrets
    /// ([`crate::keystore`]), or in a file only this user can read where
    /// it has no such place. It must be the key of the fleet this device
    /// is in.
    ///
    /// The key is kept behind its person: by a store that asks for them
    /// where the system has one, and otherwise by a passphrase they are
    /// asked to choose now. This is the call for a key made or handed
    /// over with the person at this device (`pace create`, joining with a
    /// code, the recovery code): where the program can ask nobody,
    /// the key is kept unprotected and the device says so.
    pub fn save_root_key(&self, key: &RootKey) -> Result<(), FleetError> {
        self.keep_root_key(key, crate::keystore::Unasked::Keep)
    }

    /// Keeps a root key an admin device offered this one (Make Admin,
    /// `pace admin add`), which this device fetched in whatever program
    /// next took the roster. One that cannot ask the person how to
    /// protect it refuses the key, unless the system itself asks for
    /// them before the key is opened: see
    /// [`Self::prepare_to_take_root_key`], called before the key is
    /// fetched at all.
    pub fn receive_root_key(&self, key: &RootKey) -> Result<(), FleetError> {
        self.keep_root_key(key, crate::keystore::Unasked::Refuse)
    }

    /// Gets this program ready to keep a root key it is about to fetch
    /// behind its person, asking them now if that is how, or says it
    /// cannot ([`crate::keystore::prepare_root`]).
    pub fn prepare_to_take_root_key(&self) -> Result<(), FleetError> {
        Ok(crate::keystore::prepare_root(&self.key_path())?)
    }

    /// Asks how a root key about to be made here is to be protected,
    /// before the fleet it belongs to is written
    /// ([`crate::keystore::prepare_new_root`]).
    pub fn prepare_new_root_key(&self) -> Result<(), FleetError> {
        Ok(crate::keystore::prepare_new_root(&self.key_path())?)
    }

    fn keep_root_key(
        &self,
        key: &RootKey,
        unasked: crate::keystore::Unasked,
    ) -> Result<(), FleetError> {
        let fleet = self
            .load()?
            .ok_or_else(|| malformed("this device isn't in a fleet"))?;
        if key.public() != fleet.root {
            return Err(FleetError::WrongRootKey);
        }
        if self.has_root_key() {
            return Ok(());
        }
        fs::create_dir_all(&self.dir).map_err(Self::io_err(&self.dir))?;
        // A key the fleet replaced goes with this: it signs nothing any
        // more.
        crate::keystore::save(&self.key_path(), KeyUse::Root, key.pkcs8(), unasked)?;
        Ok(())
    }

    /// What asks for the person before this device's root key signs,
    /// without opening it. `None` on a device that keeps none.
    pub fn root_key_presence(&self) -> Option<crate::keystore::Presence> {
        crate::keystore::presence_at(&self.key_path())
    }

    /// Whether the root key can sign now without a question to the
    /// person ([`crate::keystore::opens_unasked`]).
    pub fn root_key_opens_unasked(&self) -> bool {
        self.has_root_key() && crate::keystore::opens_unasked(&self.key_path())
    }

    /// Keeps the root key behind its person afresh (`pace admin protect`):
    /// see [`crate::keystore::protect`].
    pub fn protect_root_key(&self) -> Result<crate::keystore::Kept, FleetError> {
        Ok(crate::keystore::protect(&self.key_path())?)
    }

    /// Deletes the root key this device keeps, from wherever it is kept
    /// (its store, its note, its file): for a device the roster no
    /// longer calls an admin device, or one that stopped being one.
    /// Deleting asks for nobody: it is the key's use that is the person's.
    pub fn delete_root_key(&self) -> Result<(), FleetError> {
        Ok(crate::keystore::forget(&self.key_path())?)
    }
}
