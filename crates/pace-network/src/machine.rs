//! The machine-wide folder a host installed as a Windows service keeps
//! its key, settings and fleet in: `%ProgramData%\Pace Remote`, for
//! SYSTEM, administrators and the account that installed it.
//!
//! A service cannot keep its data in one user's profile, so `pace share
//! on` makes this folder and moves the data into it. Every
//! program on the computer (the host, `pace`, the app, the viewer) asks
//! `dir` first and falls back to the user's own folder, so they keep
//! agreeing on where the fleet is. On other systems there is no such
//! folder and `dir` is always `None`.
//!
//! Any account may make a folder in `%ProgramData%`, so a folder of that
//! name proves nothing by being there. It is used only when it is the one
//! the install made ([`judge`]): owned by SYSTEM or the Administrators
//! group, not a link to somewhere else, and with exactly the access list
//! the install gives it. Anything else is ignored, and the install sets it
//! aside before it makes its own.
//!
//! Inside it, `host` and `fleet` are the owner's to manage: the app and
//! the commands add, change and delete files there without asking for an
//! administrator. So nothing the service writes as the system account
//! lives in either. What only the service writes (its log, what it
//! records of itself, the audit log and the entries it keeps for the
//! fleet's other hosts) lives in `service` ([`service_dir`]), which the
//! owner may read and not write: a folder that an account which can
//! change the folder around it could swap for a link, under a name the
//! service writes without looking, would have the system account write
//! where that account chose. The root folder admits the owner to read
//! only, so `service` cannot be replaced either.
//!
//! Two things in `service` decide who gets in, and neither is the owner's
//! to change. `service\\key` holds the device key, for the system and
//! administrators alone. `service\\fleet` is the roster the service pinned:
//! it takes a newer one from the owner's `fleet` folder only if the root
//! key it pinned signed it ([`pinned_fleet`]), so a program running as the
//! owner cannot put a fleet of its own there.

use std::path::PathBuf;

/// On Linux and macOS: the record that this computer's host is a system
/// service (`pace share on --system`), which every program
/// on the computer reads to know it, and only an administrator writes.
///
/// A system service there keeps the host's key and the roster it pinned
/// in a folder of its own that no other account reads, so, unlike the
/// Windows folder above, nothing moves to a shared place: the owner's
/// programs keep their own fleet folder, and learn from this record that
/// the host's key is no longer theirs to read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SystemService {
    /// The account the service was installed for: the only one whose
    /// helper it talks to, and whose shells and files it will ask for.
    pub owner_uid: u32,
    pub owner: String,
    /// The host's key fingerprint, which the owner's programs can no
    /// longer read from the key itself.
    pub host_key: String,
    /// The fleet the install pinned, if the computer was in one.
    #[serde(default)]
    pub fleet: Option<String>,
    /// When, in seconds since 1970.
    #[serde(default)]
    pub installed: u64,
    /// The key the service made to replace `host_key`, until an admin
    /// device signs it in (`crate::rekey`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_key: Option<String>,
}

impl SystemService {
    /// The fingerprint of the key the service answers with under `roster`:
    /// the new one, once the roster names it.
    pub fn key_now(&self, roster: Option<&crate::fleet::Roster>) -> &str {
        match (&self.next_key, roster) {
            (Some(next), Some(roster))
                if next
                    .parse()
                    .is_ok_and(|key: crate::Fingerprint| roster.trusts_host(&key)) =>
            {
                next
            }
            _ => &self.host_key,
        }
    }
}

/// Where a system service's record is.
pub fn system_service_marker() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/Pace Remote/system.json")
    } else {
        PathBuf::from("/etc/pace-remote/system.json")
    }
}

/// The record at `path`, when an install made it: a plain file that
/// belongs to `owner` and that nobody else may write. A link, a file of
/// another account's, or one its group or everyone can write is not an
/// install and reads as none.
#[cfg(unix)]
pub fn read_system_service(path: &std::path::Path, owner: u32) -> Option<SystemService> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.uid() != owner || meta.mode() & 0o022 != 0 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// This computer's system service, when it has one: the record root
/// wrote, or on Windows the marker in the folder the install made. There
/// `owner_uid` means nothing and is zero: the account is `owner_sid`.
pub fn system_service() -> Option<SystemService> {
    #[cfg(unix)]
    {
        read_system_service(&system_service_marker(), 0)
    }
    #[cfg(windows)]
    {
        let marker: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir()?.join(MARKER)).ok()?).ok()?;
        let text = |name: &str| marker.get(name)?.as_str().map(str::to_owned);
        Some(SystemService {
            owner_uid: 0,
            owner: text("owner")?,
            host_key: text("host_key").filter(|key| !key.is_empty())?,
            fleet: text("fleet"),
            installed: marker
                .get("installed")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            next_key: text("next_key"),
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// Where a Linux or macOS system service keeps what is its own alone.
pub fn system_service_state() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/Pace Remote/service")
    } else {
        PathBuf::from("/var/lib/pace-remote")
    }
}

/// The socket a Linux or macOS system service's Tailscale node answers
/// its owner's programs at (`crate::node::Door`). The folder is the
/// service's, so nobody else can listen there.
pub fn system_service_door() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/var/run/pace-remote/tailnet.sock")
    } else {
        PathBuf::from("/run/pace-remote/tailnet.sock")
    }
}

/// Where an administrator's approval to pair this computer in is left for
/// its owner's programs to read: a statement by the service's key
/// (`crate::rekey`), of no use to any other viewing key.
pub fn vouch_file() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        system_service()?;
        Some(system_service_door().with_file_name("vouch.json"))
    }
    #[cfg(windows)]
    {
        Some(dir()?.join(SERVICE).join("vouch.json"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// The file Windows' service leaves its Tailscale node's door in: in
/// `service`, which its owner may read and nobody else but the system and
/// administrators.
pub const TAILNET_DOOR: &str = "tailnet-door.json";

/// The folder under a service's own where it keeps its Tailscale node.
pub const TAILNET: &str = "tailnet";

/// Where this computer's system service keeps its Tailscale node, on any
/// system, when it has a service. Only that service's account can read it
/// (and root or an elevated administrator).
pub fn service_tailnet() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        system_service().map(|_| system_service_state().join(TAILNET))
    }
    #[cfg(windows)]
    {
        dir().map(|machine| machine.join(SERVICE).join(TAILNET))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

/// [`service_tailnet`], when this process may open it: root, or an elevated
/// administrator, whose `pace tailnet` then changes the service's node.
pub fn admin_tailnet() -> Option<PathBuf> {
    service_tailnet().filter(|home| std::fs::read_dir(home).is_ok())
}

/// The file whose presence says this computer's host is a service.
pub const MARKER: &str = "machine.json";

/// The system account's SID.
pub const SYSTEM: &str = "S-1-5-18";
/// The Administrators group's SID.
pub const ADMINISTRATORS: &str = "S-1-5-32-544";

/// What the install lets the owner do to the folder itself and the files
/// directly in it (the marker): read and list, nothing that writes,
/// deletes, renames or changes an access list. `FILE_GENERIC_READ |
/// FILE_GENERIC_EXECUTE`.
pub const OWNER_ON_FOLDER: u32 = 0x0012_00a9;

/// `OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE`.
pub const INHERIT_ALL: u8 = 0x3;
/// `OBJECT_INHERIT_ACE`: files directly in the folder.
pub const INHERIT_FILES: u8 = 0x1;

/// The folder inside the machine-wide folder that only the service
/// writes ([`service_dir`]).
pub const SERVICE: &str = "service";

/// The folder in `service` that holds the device key: the system's and
/// administrators', and no other account's.
pub const KEY: &str = "key";

/// The folder in `service` that holds the roster the service pinned.
pub const PINNED: &str = "fleet";

/// What a pinned fleet is made of: what a host reads to decide who is
/// admitted, and never the root key.
pub const PINNED_FILES: [&str; 5] = [
    "root.pub",
    "roster.json",
    "removed.json",
    "removals.json",
    "notes.json",
];

/// Where a host whose data is in `data_dir` keeps its key: for the Windows
/// service in `service\\key`, which its owner cannot read, and anywhere else
/// in the data folder.
pub fn host_key_path(data_dir: &std::path::Path) -> PathBuf {
    match dir() {
        Some(machine) if data_dir.starts_with(&machine) => {
            machine.join(SERVICE).join(KEY).join("device-key.pem")
        }
        _ => data_dir.join("device-key.pem"),
    }
}

/// The fleet the Windows service holds to: its own copy, which its owner
/// may read and not change.
pub fn pinned_fleet() -> Option<PathBuf> {
    Some(dir()?.join(SERVICE).join(PINNED))
}

/// Where a host keeps what only it writes: its log, the record of itself,
/// the audit log and the entries it keeps for the fleet's other hosts.
///
/// For a host installed as a Windows service (whose `data_dir` is the
/// machine-wide folder's `host`), the `service` folder beside it, which
/// the owner may read and not write. Anywhere else the host's own data
/// folder, where a host runs as the person whose files these are.
pub fn service_dir(data_dir: &std::path::Path) -> PathBuf {
    match dir() {
        Some(machine) if data_dir.starts_with(&machine) => machine.join(SERVICE),
        _ => data_dir.to_path_buf(),
    }
}

/// Makes `dir` if it is not there: the machine-wide folder's `service`
/// with an access list of its own (the system account and administrators
/// may change it, the install's owner may only read it), any other folder
/// as the plain one its parent gives it.
pub fn make_service_dir(dir: &std::path::Path) -> std::io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    #[cfg(windows)]
    if path().is_some_and(|machine| dir == machine.join(SERVICE)) {
        let owner = owner_sid().ok_or_else(|| {
            std::io::Error::other("the device folder's marker doesn't name an owner")
        })?;
        return crate::winacl::make_dir(
            dir,
            &format!(
                "O:BAG:SYD:P(A;OICI;FA;;;{SYSTEM})(A;OICI;FA;;;{ADMINISTRATORS})\
                 (A;OICI;0x{OWNER_ON_FOLDER:x};;;{owner})"
            ),
        );
    }
    std::fs::create_dir_all(dir)
}

/// The SID of the account the machine-wide folder was installed for, as
/// its marker names it.
pub fn owner_sid() -> Option<String> {
    let marker: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir()?.join(MARKER)).ok()?).ok()?;
    let sid = marker.get("owner_sid")?.as_str()?;
    (!sid.is_empty()).then(|| sid.to_owned())
}

/// One entry of an access list, as [`judge`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The SID, as `S-1-...` text.
    pub sid: String,
    /// An allow entry; false for anything else (deny, audit, object).
    pub allow: bool,
    pub mask: u32,
    pub flags: u8,
}

/// The facts about the folder that decide whether it is trusted.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The folder is a junction or a symbolic link.
    pub link: bool,
    /// Its owner's SID.
    pub owner: String,
    /// Its access list takes nothing from `%ProgramData%`.
    pub protected: bool,
    pub entries: Vec<Entry>,
}

/// Whether the folder is the one `pace share on` made, and
/// whose: the SID of the account it was installed for, or why not. It must
/// not be a link; it must belong to SYSTEM or the Administrators group (an
/// owner can always rewrite an object's access list, and any account that
/// made the folder first would own it); its access list must be protected
/// from `%ProgramData%`'s, which lets every account add files; and it must
/// hold exactly what the install puts there: SYSTEM and Administrators,
/// and one user account that may read and nothing more.
pub fn judge(facts: &Facts) -> Result<String, String> {
    if facts.link {
        return Err("it is a link to another folder".to_owned());
    }
    if facts.owner != SYSTEM && facts.owner != ADMINISTRATORS {
        return Err(format!(
            "it belongs to {}, not to the system or the administrators, and whoever owns a \
             folder can change who may use it",
            facts.owner
        ));
    }
    if !facts.protected {
        return Err(
            "its access list takes entries from the folder around it, which lets any account \
             add files"
                .to_owned(),
        );
    }
    let mut owner = None;
    for entry in &facts.entries {
        if !entry.allow {
            return Err(format!(
                "its access list holds an entry of a kind the install never writes (for {})",
                entry.sid
            ));
        }
        if entry.sid == SYSTEM || entry.sid == ADMINISTRATORS {
            continue;
        }
        let user = entry.sid.starts_with("S-1-5-21-");
        let reads_only = entry.mask & !OWNER_ON_FOLDER == 0;
        if !user || !reads_only || owner.is_some() {
            return Err(format!(
                "its access list also lets {} in{}",
                entry.sid,
                if user && owner.is_none() {
                    " to change it"
                } else {
                    ""
                }
            ));
        }
        owner = Some(entry.sid.clone());
    }
    owner.ok_or_else(|| "its access list names no account it was installed for".to_owned())
}

/// Access that lets an account change a file or who may use it: writing
/// or appending, deleting, its access list, its owner, and the generic
/// rights that take those in.
const CHANGES_FILE: u32 = 0x2 | 0x4 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x1000_0000 | 0x4000_0000;

/// `INHERIT_ONLY_ACE`: an entry for what is made inside, not for this.
const INHERIT_ONLY: u8 = 0x8;

/// Whether a file that decides something is changed only by those who
/// may: SYSTEM, Administrators and the accounts in `may`. Windows' answer
/// to a Unix file's owner and mode. A link is refused, as is an owner
/// outside that list (an owner can always rewrite the access list), any
/// other account allowed to change it, and an entry of a kind this does
/// not read. A deny entry only takes away, so it is passed over.
pub fn only_these_change(facts: &Facts, may: &[&str]) -> Result<(), String> {
    let trusted = |sid: &str| sid == SYSTEM || sid == ADMINISTRATORS || may.contains(&sid);
    if facts.link {
        return Err("it is a link to somewhere else".to_owned());
    }
    if !trusted(&facts.owner) {
        return Err(format!("it belongs to {}", facts.owner));
    }
    for entry in &facts.entries {
        if entry.flags & INHERIT_ONLY != 0 {
            continue;
        }
        if !entry.sid.starts_with("S-1-") {
            return Err(format!("its access list holds {}", entry.sid));
        }
        if entry.allow && entry.mask & CHANGES_FILE != 0 && !trusted(&entry.sid) {
            return Err(format!("{} can change it", entry.sid));
        }
    }
    Ok(())
}

/// [`only_these_change`] for the file at `path`, for the account running
/// this: that account, and in the machine-wide folder the account it was
/// installed for, whose programs write there too. Accounts are named for
/// people in the answer.
#[cfg(windows)]
pub fn check_who_changes(path: &std::path::Path) -> Result<(), String> {
    let facts = crate::winacl::folder_facts(path)
        .map_err(|e| format!("its access list can't be read ({e})"))?;
    let me = crate::winacl::current_user_sid()
        .map_err(|e| format!("this program can't tell which account it is ({e})"))?;
    let owner = dir()
        .filter(|machine| path.starts_with(machine))
        .and_then(|_| owner_sid());
    let mut may = vec![me.as_str()];
    may.extend(owner.as_deref());
    only_these_change(&facts, &may).map_err(|mut why| {
        for sid in std::iter::once(&facts.owner).chain(facts.entries.iter().map(|e| &e.sid)) {
            if sid.starts_with("S-1-") && why.contains(sid.as_str()) {
                why = why.replace(sid.as_str(), &crate::winacl::account_name_of(sid));
            }
        }
        why
    })
}

/// What is at the machine-wide folder's place.
#[derive(Debug, Clone)]
pub enum Folder {
    /// Nothing, or a folder with no marker: the host is not a service.
    Absent,
    /// The folder the install made, for the account with this SID.
    Trusted { path: PathBuf, owner: String },
    /// A folder with a marker that is not the install's, and why.
    Untrusted { path: PathBuf, why: String },
    /// A folder with a marker this account may not look at: another
    /// account's install, or one an administrator must look at.
    Unreadable { path: PathBuf },
}

/// Where the machine-wide folder is, whether or not it exists.
pub fn path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Pace Remote"))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// What is at the machine-wide folder's place, judged ([`judge`]).
pub fn folder() -> Folder {
    let Some(path) = path() else {
        return Folder::Absent;
    };
    if !path.join(MARKER).is_file() {
        return Folder::Absent;
    }
    #[cfg(windows)]
    {
        match crate::winacl::folder_facts(&path) {
            Ok(facts) => match judge(&facts) {
                Ok(owner) => Folder::Trusted { path, owner },
                Err(mut why) => {
                    // Accounts by name, for people.
                    for sid in
                        std::iter::once(&facts.owner).chain(facts.entries.iter().map(|e| &e.sid))
                    {
                        if sid.starts_with("S-1-") && why.contains(sid.as_str()) {
                            why = why.replace(sid.as_str(), &crate::winacl::account_name_of(sid));
                        }
                    }
                    Folder::Untrusted { path, why }
                }
            },
            // An account the folder does not admit cannot read its access
            // list: it is not this account's folder either way.
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                Folder::Unreadable { path }
            }
            Err(e) => Folder::Untrusted {
                path,
                why: format!("its access list can't be read ({e})"),
            },
        }
    }
    #[cfg(not(windows))]
    {
        Folder::Untrusted {
            path,
            why: "there is no device-wide folder on this system".to_owned(),
        }
    }
}

/// The machine-wide folder, when the host is installed as a service and
/// the folder is the one the install made. A folder that only looks like
/// it is ignored, and said so once in the log.
pub fn dir() -> Option<PathBuf> {
    match folder() {
        Folder::Trusted { path, .. } => Some(path),
        Folder::Untrusted { path, why } => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(
                    "ignoring {}: it looks like a Windows service's folder, but {why}. This \
                     program uses its own folder instead. An administrator can look at it and \
                     delete it; `pace share on` sets it aside",
                    path.display()
                )
            });
            None
        }
        Folder::Absent | Folder::Unreadable { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    fn allow(sid: &str, mask: u32, flags: u8) -> Entry {
        Entry {
            sid: sid.to_owned(),
            allow: true,
            mask,
            flags,
        }
    }

    /// What the install writes: SYSTEM and Administrators in full, the
    /// owner reading.
    fn installed() -> Facts {
        Facts {
            link: false,
            owner: ADMINISTRATORS.to_owned(),
            protected: true,
            entries: vec![
                allow(SYSTEM, 0x1f01ff, INHERIT_ALL),
                allow(ADMINISTRATORS, 0x1f01ff, INHERIT_ALL),
                allow(OWNER, OWNER_ON_FOLDER, INHERIT_FILES),
            ],
        }
    }

    /// What only the host writes never lands in a folder its owner can
    /// change: inside the machine folder it goes to `service`, and
    /// anywhere else (a host that runs as the person whose files these
    /// are) it stays where it was.
    #[test]
    fn the_hosts_own_files_leave_the_folders_the_owner_manages() {
        let machine = std::path::Path::new("/machine/Pace Remote");
        let service = machine.join(SERVICE);
        // What `dir` found, stood in for: the real one asks Windows.
        let route = |data_dir: &std::path::Path, found: Option<&std::path::Path>| match found {
            Some(m) if data_dir.starts_with(m) => m.join(SERVICE),
            _ => data_dir.to_path_buf(),
        };
        // A host installed as a service: its own files go beside `host`,
        // not into it, and asking twice changes nothing.
        let host = machine.join("host");
        assert_eq!(route(&host, Some(machine)), service);
        assert_eq!(route(&service, Some(machine)), service);
        // A host that runs as its user keeps them where they were.
        let own = std::path::Path::new("/home/someone/.local/share/pace-remote/host");
        assert_eq!(route(own, None), own);
        // A folder that only looks like the machine folder's (`dir` gives
        // `None` for one the install did not make) is not routed either.
        assert_eq!(route(&host, None), host);
    }

    /// A settings file decides who may log in, so it is read only if no
    /// account but the system, the administrators and its own can change
    /// it, by its access list or by owning it.
    #[test]
    fn a_file_another_account_can_change_is_refused() {
        const FULL: u32 = 0x1f01ff;
        const READS: u32 = 0x1200a9;
        let file = |owner: &str, entries: Vec<Entry>| Facts {
            link: false,
            owner: owner.to_owned(),
            protected: true,
            entries,
        };
        let ours = || {
            vec![
                allow(SYSTEM, FULL, 0),
                allow(ADMINISTRATORS, FULL, 0),
                allow(OWNER, FULL, 0),
            ]
        };
        assert!(only_these_change(&file(OWNER, ours()), &[OWNER]).is_ok());
        assert!(only_these_change(&file(SYSTEM, ours()), &[OWNER]).is_ok());
        // Others may read it.
        let mut read = ours();
        read.push(allow("S-1-5-32-545", READS, 0));
        assert!(only_these_change(&file(OWNER, read), &[OWNER]).is_ok());
        // An entry only for what is made inside says nothing of this file.
        let mut inside = ours();
        inside.push(allow(OTHER, FULL, INHERIT_ONLY));
        assert!(only_these_change(&file(OWNER, inside), &[OWNER]).is_ok());
        // A deny entry only takes away.
        let mut denied = ours();
        denied.push(Entry {
            allow: false,
            ..allow(OTHER, FULL, 0)
        });
        assert!(only_these_change(&file(OWNER, denied), &[OWNER]).is_ok());

        // Any one way of changing it, for another account or a group.
        for who in [OTHER, "S-1-1-0", "S-1-5-11", "S-1-5-32-545"] {
            for bit in [
                0x2,
                0x4,
                0x1_0000,
                0x4_0000,
                0x8_0000,
                0x1000_0000,
                0x4000_0000,
            ] {
                let mut wide = ours();
                wide.push(allow(who, READS | bit, 0));
                assert!(
                    only_these_change(&file(OWNER, wide), &[OWNER])
                        .unwrap_err()
                        .contains(who),
                    "{who} {bit:x}"
                );
            }
        }
        // Owned by another account, which can rewrite the list.
        assert!(
            only_these_change(&file(OTHER, ours()), &[OWNER])
                .unwrap_err()
                .contains("belongs")
        );
        // No list at all reads as everyone in full (`entries_of`).
        assert!(
            only_these_change(&file(OWNER, vec![allow("S-1-1-0", FULL, 0)]), &[OWNER]).is_err()
        );
        // A link, and an entry of a kind this does not read.
        let link = Facts {
            link: true,
            ..file(OWNER, ours())
        };
        assert!(only_these_change(&link, &[OWNER]).is_err());
        let mut odd = ours();
        odd.push(Entry {
            sid: "an entry of type 9".to_owned(),
            allow: false,
            mask: 0,
            flags: 0,
        });
        assert!(only_these_change(&file(OWNER, odd), &[OWNER]).is_err());
    }

    /// The machine-wide folder is trusted only as the install left it:
    /// another account that made a folder of that name first, or widened
    /// its access list, or put a link there, is refused.
    #[test]
    fn only_the_folder_the_install_made_is_trusted() {
        assert_eq!(judge(&installed()).unwrap(), OWNER);
        let system_owned = Facts {
            owner: SYSTEM.to_owned(),
            ..installed()
        };
        assert_eq!(judge(&system_owned).unwrap(), OWNER);

        let refused = |change: &dyn Fn(&mut Facts)| {
            let mut facts = installed();
            change(&mut facts);
            judge(&facts).unwrap_err()
        };
        // Made first by another account, which owns it.
        assert!(refused(&|f| f.owner = OTHER.to_owned()).contains("belongs to"));
        // A link to somewhere else.
        assert!(refused(&|f| f.link = true).contains("link"));
        // Taking entries from %ProgramData%, where Users may add files.
        assert!(refused(&|f| f.protected = false).contains("folder around it"));
        // Everyone, Users or Authenticated Users let in.
        for group in ["S-1-1-0", "S-1-5-32-545", "S-1-5-11"] {
            assert!(
                refused(&|f| f.entries.push(allow(group, 0x1200a9, INHERIT_ALL))).contains(group)
            );
        }
        // The owner allowed to write, delete or change the list there.
        for extra in [0x2, 0x4, 0x10000, 0x40000, 0x80000, 0x1f01ff] {
            assert!(
                refused(&|f| f.entries[2].mask |= extra).contains("to change it"),
                "{extra:x}"
            );
        }
        // A second account, a deny entry, or no account at all.
        assert!(refused(&|f| f.entries.push(allow(OTHER, OWNER_ON_FOLDER, 0))).contains(OTHER));
        assert!(refused(&|f| f.entries[2].allow = false).contains("kind"));
        assert!(
            refused(&|f| {
                f.entries.pop();
            })
            .contains("no account")
        );
    }
}
