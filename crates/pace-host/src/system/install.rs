//! Turning the system service on and off: `pace share on
//! --system` and `pace share off`, run as root, once, by an
//! administrator (docs/linux.md and docs/macos.md, "The System Service").
//!
//! Both run as root between folders a less privileged account can write,
//! so what they act on comes from nothing that account controls:
//!
//! - **The owner is named by the administrator** (`--owner`, or whoever
//!   `sudo` or the system's own prompt says asked), and kept by number in
//!   a marker only root can write.
//! - **Root opens nothing in the owner's home folder.** The key, the
//!   viewers and the fleet are read there, and put back there, by a
//!   process that has become the owner first ([`hand_over`],
//!   [`take_back`]): a link planted in that folder then leads only where
//!   the owner could already go.
//! - **The service's folder is made fresh,** filled while it is still
//!   root's alone, and only then given to the service's account and moved
//!   into place.
//! - **The fleet is pinned.** The roster and the root key it is checked
//!   against are copied into the service's folder, which the owner cannot
//!   write. From then on the service takes a newer roster only when that
//!   root key signed it, from whoever brings it.
//! - **The programs must be root's.** A service started from a folder its
//!   user could write would hand the service to any program running as
//!   that user: an AppImage or a build folder is refused, with the reason.

use super::{ACCOUNT, Marker, Places};
use anyhow::Context;
#[cfg(target_os = "linux")]
use anyhow::bail;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// The units the package ships (Linux).
pub const SERVICE_UNIT: &str = "pace-host-system.service";
#[cfg(target_os = "linux")]
pub const KEEPER_SOCKET: &str = "pace-host-keeper.socket";
pub const KEEPER_UNIT: &str = "pace-host-keeper.service";
pub const HELPER_UNIT: &str = "pace-host-helper.service";

/// The files of a fleet folder the service is given: what a host reads to
/// decide who is admitted. Never the fleet's root key, which stays with
/// its owner.
const PACE_FILES: [&str; 5] = [
    "root.pub",
    "roster.json",
    "removed.json",
    "removals.json",
    "notes.json",
];

/// The most one file handed over may hold, and all of them together.
const MAX_FILE: u64 = 1 << 20;
const MAX_BUNDLE: u64 = 8 << 20;

/// The audit log's file, in a host's data folder.
const AUDIT: &str = "audit.jsonl";
/// The most of an audit log that crosses between the owner and the service.
const MAX_AUDIT: u64 = 1 << 30;

/// What crosses between the owner's folders and the service's, as one
/// message between two processes.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Bundle {
    /// The host's device key (PEM), if the owner had one.
    pub key: Option<String>,
    /// The fleet folder's files, by name.
    pub fleet: BTreeMap<String, String>,
    /// The built-in Tailscale's identity, going back to the owner.
    #[serde(default)]
    pub tailnet: Option<TailnetIdentity>,
}

/// This computer's device on the tailnet, as it moves to the service and
/// back: the same device, with the same name and address, and no new
/// sign-in. Like the host's key it is in one place at a time.
#[derive(Debug, Serialize, Deserialize)]
pub struct TailnetIdentity {
    /// The node's state file, with its private keys.
    pub state: String,
    /// Its settings file: the control server and the name it goes by.
    pub settings: Option<String>,
}

/// The node's state file, inside a tailnet folder.
const TAILNET_STATE: &str = "state/tailscaled.state";
const TAILNET_SETTINGS: &str = "settings.json";

/// A person's account, from the system's own list.
#[derive(Debug, Clone)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

/// The account with user ID `uid`.
pub fn account_of(uid: u32) -> Option<Account> {
    let mut buf = vec![0u8; 8192];
    // SAFETY: an all-zero passwd is valid as an out-parameter.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and `buf` is as long as
    // its length says; the strings the result points to live in `buf`,
    // which is read before it goes.
    let r = unsafe {
        libc::getpwuid_r(
            uid,
            &mut entry,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut found,
        )
    };
    if r != 0 || found.is_null() {
        return None;
    }
    // SAFETY: both point at NUL-terminated strings in `buf`.
    let (name, home) = unsafe {
        (
            std::ffi::CStr::from_ptr(entry.pw_name),
            std::ffi::CStr::from_ptr(entry.pw_dir),
        )
    };
    Some(Account {
        name: name.to_string_lossy().into_owned(),
        uid: entry.pw_uid,
        gid: entry.pw_gid,
        home: PathBuf::from(
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(home.to_bytes()),
        ),
    })
}

/// The account named `name`.
pub fn account_named(name: &str) -> Option<Account> {
    #[cfg(target_os = "linux")]
    let uid = super::keeper::uid_of(name)?;
    #[cfg(not(target_os = "linux"))]
    let uid = {
        let c = std::ffi::CString::new(name).ok()?;
        // SAFETY: getpwnam with a NUL-terminated name; the result is read
        // at once, before any other call that could reuse its storage.
        let entry = unsafe { libc::getpwnam(c.as_ptr()) };
        if entry.is_null() {
            return None;
        }
        // SAFETY: a non-null result points at a valid passwd.
        unsafe { (*entry).pw_uid }
    };
    account_of(uid)
}

/// Whom the service is installed for: the account the administrator
/// named, else whoever asked for root (`sudo` and the system's own prompt
/// both say). Never root itself, and never an account without a home.
fn owner(named: Option<&str>) -> anyhow::Result<Account> {
    let account = match named {
        Some(name) => account_named(name)
            .with_context(|| format!("this computer has no account named {name:?}"))?,
        None => {
            let asked = ["SUDO_UID", "PKEXEC_UID"]
                .iter()
                .find_map(|v| std::env::var(v).ok()?.parse::<u32>().ok())
                .context(
                    "say whose computer this is: --owner NAME (the account whose desktop, \
                     shells and files the service serves)",
                )?;
            account_of(asked)
                .with_context(|| format!("this computer has no account with number {asked}"))?
        }
    };
    anyhow::ensure!(
        account.uid != 0,
        "the service is installed for a person's account, not for root: nothing Pace Remote \
         runs for a caller ever runs as root. Name the account with --owner"
    );
    anyhow::ensure!(
        account.home.is_dir(),
        "{} has no home folder ({})",
        account.name,
        account.home.display()
    );
    Ok(account)
}

fn ensure_root(what: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        super::my_uid() == 0,
        "{what} needs an administrator: run it with sudo, or use the button in the app, \
         which asks through the system's own prompt"
    );
    Ok(())
}

/// Whether `path` and every folder above it belong to root and can be
/// written by nobody else: the test for a program root may run as a
/// service.
pub fn roots_alone(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    let path = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    for part in path.ancestors() {
        let meta = std::fs::metadata(part).map_err(|e| format!("{}: {e}", part.display()))?;
        if meta.uid() != 0 {
            return Err(format!(
                "{} belongs to user {}, not to root",
                part.display(),
                meta.uid()
            ));
        }
        // A folder others may write is safe only with the sticky bit,
        // which lets nobody replace another's file (`/tmp`): and a
        // program is never run from one.
        if meta.mode() & 0o022 != 0 {
            return Err(format!("{} can be written by others", part.display()));
        }
    }
    Ok(())
}

/// The groups `account` belongs to, its own first, as many as this system
/// lets a process hold (16 on a Mac).
fn groups_of(account: &Account) -> anyhow::Result<Vec<libc::gid_t>> {
    let name = std::ffi::CString::new(account.name.as_str())
        .context("an account's name holds a NUL byte")?;
    let mut groups: Vec<libc::gid_t> = vec![0; 64];
    loop {
        let mut count = groups.len() as libc::c_int;
        // SAFETY: a NUL-terminated name, and a buffer of `count` group IDs
        // (a Mac declares them as `c_int`, the same size).
        let found = unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                account.gid as _,
                groups.as_mut_ptr().cast(),
                &mut count,
            )
        };
        if found >= 0 {
            groups.truncate(count.max(0) as usize);
            break;
        }
        let wanted = (count.max(0) as usize).max(groups.len() * 2);
        anyhow::ensure!(
            wanted <= 1 << 16,
            "cannot list the groups of {}",
            account.name
        );
        groups.resize(wanted, 0);
    }
    groups.retain(|group| *group != account.gid);
    groups.insert(0, account.gid);
    // SAFETY: sysconf only reads a limit.
    let most = unsafe { libc::sysconf(libc::_SC_NGROUPS_MAX) };
    if most > 0 {
        groups.truncate(most as usize);
    }
    Ok(groups)
}

/// A command run as `account`, with nothing of root's environment but the
/// administrator's choice of where keys go.
///
/// The change of identity is done here and not with `Command::uid` and
/// `gid`. Those call `setgid` and then `setgroups(0)`, and on a Mac the first
/// entry of the group list *is* the effective group, so emptying the list
/// after `setgid` left a process meant to be the owner in group 0 (`wheel`).
/// Here the list comes first, and is the account's own. They also leave the
/// caller's folder only after becoming the account; `current_dir` runs
/// before this closure, so the process is at `/` while it is still root and
/// nothing about where the administrator stood reaches the owner's process.
///
/// On a Mac the owner's process must also be in the owner's own audit
/// session: the Secure Enclave, which seals their host key, refuses a
/// process of theirs in another session (CryptoTokenKit error -3). An
/// administrator's prompt (the app's switch, `osascript`) runs root in a
/// session of its own. `launchctl asuser` moves a process there, and only
/// root may ask it to, so root runs this program through it and the
/// program becomes the account as it starts ([`become_account_if_asked`]).
pub fn as_account(account: &Account, args: &[&str]) -> anyhow::Result<Command> {
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    // Listed before the fork: looking up an account is not safe after it.
    // SAFETY: geteuid has no arguments and cannot fail.
    let root = unsafe { libc::geteuid() } == 0;
    let groups = if root {
        groups_of(account)?
    } else {
        Vec::new()
    };
    let (uid, gid) = (account.uid, account.gid);
    #[cfg(target_os = "macos")]
    if root {
        let list: Vec<String> = groups.iter().map(|g| g.to_string()).collect();
        let mut cmd = Command::new("/bin/launchctl");
        cmd.arg("asuser")
            .arg(uid.to_string())
            .arg(exe)
            .args(args)
            .env_clear()
            .env(BECOME, format!("{uid}:{gid}:{}", list.join(",")))
            .env("HOME", &account.home)
            .env("USER", &account.name)
            .env("LOGNAME", &account.name)
            .env("PATH", "/usr/bin:/bin")
            .current_dir("/");
        if let Some(store) = pace_network::keystore::choice() {
            cmd.env(pace_network::keystore::VARIABLE, store);
        }
        return Ok(cmd);
    }
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env_clear()
        .env("HOME", &account.home)
        .env("USER", &account.name)
        .env("LOGNAME", &account.name)
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/");
    // SAFETY: between fork and exec this makes only async-signal-safe
    // calls, on memory moved into the closure, and allocates nothing (an
    // `io::Error` from a number does not).
    unsafe {
        cmd.pre_exec(move || {
            if root && libc::setgroups(groups.len() as _, groups.as_ptr()) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::setgid(gid) != 0 || libc::setuid(uid) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Nothing runs as the account while holding anything of root's.
            if libc::getuid() != uid
                || libc::geteuid() != uid
                || libc::getgid() != gid
                || libc::getegid() != gid
            {
                return Err(std::io::Error::from_raw_os_error(libc::EPERM));
            }
            Ok(())
        });
    }
    if let Some(store) = pace_network::keystore::choice() {
        cmd.env(pace_network::keystore::VARIABLE, store);
    }
    Ok(cmd)
}

/// Set by [`as_account`] on a Mac for the program it runs, as root, through
/// `launchctl asuser`: `uid:gid:groups` to become before anything else.
#[cfg(target_os = "macos")]
const BECOME: &str = "PACE_BECOME_ACCOUNT";

/// The first thing `pace-host` does on a Mac: when root started it through
/// [`as_account`], it becomes that account, or ends. Only ever a drop: a
/// process that is not root is left as it is.
#[cfg(target_os = "macos")]
pub fn become_account_if_asked() {
    let Some(asked) = std::env::var_os(BECOME) else {
        return;
    };
    // SAFETY: at the start of `main`, before any other thread exists.
    unsafe { std::env::remove_var(BECOME) };
    // SAFETY: geteuid has no arguments and cannot fail.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let parsed = (|| {
        let text = asked.to_str()?;
        let mut parts = text.splitn(3, ':');
        let uid: libc::uid_t = parts.next()?.parse().ok()?;
        let gid: libc::gid_t = parts.next()?.parse().ok()?;
        let groups = parts
            .next()?
            .split(',')
            .filter(|g| !g.is_empty())
            .map(|g| g.parse().ok())
            .collect::<Option<Vec<libc::gid_t>>>()?;
        Some((uid, gid, groups))
    })();
    let Some((uid, gid, groups)) =
        parsed.filter(|(uid, _, groups)| *uid != 0 && !groups.is_empty())
    else {
        eprintln!("pace-host: asked to become another account, in words it cannot read");
        std::process::exit(1);
    };
    // SAFETY: plain system calls on a list that lives across them.
    let became = unsafe {
        libc::setgroups(groups.len() as _, groups.as_ptr().cast()) == 0
            && libc::setgid(gid) == 0
            && libc::setuid(uid) == 0
            && libc::getuid() == uid
            && libc::geteuid() == uid
            && libc::getgid() == gid
            && libc::getegid() == gid
    };
    if !became {
        eprintln!(
            "pace-host: could not become account {uid}: {}",
            std::io::Error::last_os_error()
        );
        std::process::exit(1);
    }
}

/// Removes the host the owner ran as their own service, which holds the
/// key and the port the system service takes over, and says so when
/// there was one. `command` is the owner's own `service uninstall`, run
/// as them: root changes nothing in their home folder.
pub fn owner_service_removed(owner: &Account, mut command: Command) -> Option<String> {
    let out = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .contains("removed ")
        .then(|| {
            format!(
                "Removed {}'s own service, the host that started when they signed in: the \
                 system service takes its place.",
                owner.name
            )
        })
}

/// Asks a process running as the owner for the owner's key, viewers and
/// fleet (`pace-host service hand-over`).
fn ask_owner(account: &Account) -> anyhow::Result<Bundle> {
    let mut child = as_account(account, &["service", "hand-over"])?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the hand-over as the owner")?;
    let mut text = Vec::new();
    child
        .stdout
        .take()
        .expect("piped")
        .take(MAX_BUNDLE + 1)
        .read_to_end(&mut text)?;
    let status = child.wait()?;
    anyhow::ensure!(status.success(), "the hand-over as {} failed", account.name);
    anyhow::ensure!(
        text.len() as u64 <= MAX_BUNDLE,
        "{}'s Pace Remote folder holds more than a fleet's files",
        account.name
    );
    serde_json::from_slice(&text).context("the hand-over's answer cannot be read")
}

/// Hands `bundle` to a process running as the owner, which puts it in
/// the owner's folders (`pace-host service take-back`).
fn give_owner(account: &Account, bundle: &Bundle) -> anyhow::Result<String> {
    let mut child = as_account(account, &["service", "take-back"])?
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the hand-back as the owner")?;
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(&serde_json::to_vec(bundle)?)?;
    let out = child.wait_with_output()?;
    anyhow::ensure!(
        out.status.success(),
        "the hand-back to {} failed",
        account.name
    );
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A plain file's text, when it is one and is small: never a link, a
/// device or a pipe.
fn plain(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// [`plain`], for a file root reads in the service's folder, which a less
/// privileged account writes: also the service's own, and with no second
/// name, so that it cannot be another account's file under this name.
///
/// The file is opened without following a link and checked as it was
/// opened, so what is read is what was checked: the account cannot swap
/// a link in between.
fn plain_of(path: &Path, uid: u32) -> Option<String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if meta.uid() != uid || meta.nlink() != 1 || !meta.is_file() || meta.len() > MAX_FILE {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_FILE).read_to_string(&mut text).ok()?;
    Some(text)
}

/// What `pace-host service give-key` answers: the key as PEM, or why a
/// key that is there would not open.
#[derive(Serialize, Deserialize, Default)]
pub struct GivenKey {
    pem: Option<String>,
    error: Option<String>,
}

/// The key at `key` as PEM, read by whoever owns the folder: from its
/// file, or out of a store a note names.
fn own_key(key: &Path) -> GivenKey {
    use pace_network::keystore::{self, KeyError};
    if let Some(text) = plain(key) {
        return GivenKey {
            pem: Some(text),
            error: None,
        };
    }
    match keystore::load(key, pace_network::KeyUse::Host) {
        Ok(opened) => GivenKey {
            pem: opened
                .and_then(|opened| opened.pkcs8)
                .map(|der| keystore::pem_of(&der)),
            error: None,
        },
        // Its reason alone: the advice with it is for a device's own key.
        Err(KeyError::Unopened { reason, .. }) => GivenKey {
            pem: None,
            error: Some(reason),
        },
        Err(e) => GivenKey {
            pem: None,
            error: Some(e.to_string()),
        },
    }
}

/// `pace-host service give-key`, as the service's account: prints one of
/// its keys, for root to give back or to let a device join with.
#[cfg(target_os = "linux")]
pub fn give_key(key: &Path) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string(&own_key(key))?);
    Ok(())
}

/// The service's host key as PEM, to give it back. `Err` says why a key
/// that is there would not open.
///
/// On Linux the service's folder belongs to its own account, which is
/// less privileged than root, so root does not open anything in it: a
/// process running as that account reads the key and prints it, and
/// root takes only a key it can parse from what it prints.
#[cfg(target_os = "linux")]
fn service_key(key: &Path, uid: u32) -> Result<Option<String>, String> {
    let read = || -> anyhow::Result<GivenKey> {
        let (_, gid) = platform::service_account()?;
        let account = Account {
            name: ACCOUNT.to_owned(),
            uid,
            gid,
            home: Places::system().state(),
        };
        let key = key.to_str().context("the key's path is not text")?;
        let mut child = as_account(&account, &["service", "give-key", "--key", key])?
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("cannot start the system service's account to read its key")?;
        let mut text = Vec::new();
        child
            .stdout
            .take()
            .expect("piped")
            .take(MAX_FILE + 1)
            .read_to_end(&mut text)?;
        let status = child.wait()?;
        anyhow::ensure!(
            status.success() && text.len() as u64 <= MAX_FILE,
            "the system service's account could not read its key"
        );
        serde_json::from_slice(&text).context("what the service's account said is not a key")
    };
    let given = read().map_err(|e| format!("{e:#}"))?;
    if let Some(error) = given.error {
        return Err(error);
    }
    match given.pem {
        Some(pem) if pace_network::Identity::from_pem(&pem).is_err() => {
            Err("the system service's key file does not hold a key".to_owned())
        }
        pem => Ok(pem),
    }
}

/// The same where the service runs as root (a Mac): its folder is root's
/// own, and only a plain file is taken at the key's name.
#[cfg(not(target_os = "linux"))]
fn service_key(key: &Path, uid: u32) -> Result<Option<String>, String> {
    use pace_network::keystore;
    if let Some(text) = plain_of(key, uid) {
        return Ok(Some(text));
    }
    if std::fs::symlink_metadata(key).is_ok() {
        return Err(format!("{} is not a plain file", key.display()));
    }
    // The note is the service's own plain file, or it is not read.
    if plain_of(&keystore::note_path(key), uid).is_none() {
        return Ok(None);
    }
    let given = own_key(key);
    match given.error {
        Some(error) => Err(error),
        None => Ok(given.pem),
    }
}

/// Whether the service holds a key: a file or note in its folder, or a
/// credential the TPM sealed.
fn service_holds_key(places: &Places) -> bool {
    #[cfg(target_os = "linux")]
    if places.credential("device-key").exists() {
        return true;
    }
    pace_network::keystore::exists(&places.state().join("host/device-key.pem"))
}

/// One of the service's keys as PEM (`name` without its extension): from
/// the credential the TPM sealed, or from its folder.
fn named_key(places: &Places, name: &str, uid: u32) -> Result<Option<String>, String> {
    #[cfg(target_os = "linux")]
    {
        let sealed = places.credential(name);
        if sealed.exists() {
            return platform::unseal(&sealed, name).map(Some);
        }
    }
    service_key(
        &places.state().join("host").join(format!("{name}.pem")),
        uid,
    )
}

/// The key to hand back when the service is turned off: the one the roster
/// names. A new key no admin device signed in is dropped.
fn key_to_give_back(places: &Places, uid: u32) -> Result<Option<String>, String> {
    let current = named_key(places, "device-key", uid)?;
    let Some(next) = named_key(places, "device-key-next", uid)? else {
        return Ok(current);
    };
    let named = pace_network::Identity::from_pem(&next).is_ok_and(|key| {
        pace_network::fleet::FleetDir::new(places.state().join("fleet"))
            .load()
            .ok()
            .flatten()
            .is_some_and(|f| f.roster.trusts_host(&key.fingerprint()))
    });
    Ok(if named || current.is_none() {
        Some(next)
    } else {
        current
    })
}

/// The key that speaks for this computer from here on, as PEM: the new one
/// if the service has one, else its only one.
pub fn key_that_speaks(places: &Places) -> anyhow::Result<String> {
    let uid = platform::service_account()?.0;
    let read = |name| named_key(places, name, uid).map_err(anyhow::Error::msg);
    match read("device-key-next")? {
        Some(next) => Ok(next),
        None => read("device-key")?.context("the system service holds no key"),
    }
}

/// The user ID the system service runs as (root on a Mac), where this
/// computer has such an account.
pub fn service_uid() -> Option<u32> {
    platform::service_account().ok().map(|(uid, _)| uid)
}

/// Runs this program as the system service's own account, with nothing
/// of root's environment: for what is kept in the service's folder,
/// which that account owns and root therefore does not write into.
#[cfg(target_os = "linux")]
pub fn as_the_service(args: &[&str]) -> anyhow::Result<std::process::ExitStatus> {
    let (uid, gid) = platform::service_account()?;
    let account = Account {
        name: ACCOUNT.to_owned(),
        uid,
        gid,
        home: Places::system().state(),
    };
    as_account(&account, args)?
        .stdin(Stdio::null())
        .status()
        .context("cannot run as the system service's account")
}

/// `pace-host service hand-over --library`, as the owner: the owner's
/// own copy of Cisco's OpenH264, if there is one, on standard output.
pub fn hand_over_library() -> anyhow::Result<()> {
    if let Some(bytes) = crate::codec::own_copy() {
        std::io::stdout().write_all(&bytes)?;
    }
    Ok(())
}

/// Asks a process running as the owner for the owner's copy of Cisco's
/// OpenH264. What comes back is another account's word and is kept only
/// if it is, byte for byte, the file Cisco published: then its name.
fn owners_library(account: &Account) -> Option<(&'static str, Vec<u8>)> {
    let mut child = as_account(account, &["service", "hand-over", "--library"])
        .ok()?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut bytes = Vec::new();
    child
        .stdout
        .take()?
        .take(crate::codec::MOST + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let _ = child.kill();
    let _ = child.wait();
    crate::codec::name_of_ciscos(&bytes).map(|name| (name, bytes))
}

/// `pace-host service hand-over`, as the owner: prints the owner's host
/// key and fleet as one bundle. With `remove`, deletes the key
/// afterwards: it is the service's now.
pub fn hand_over(remove: bool) -> anyhow::Result<()> {
    let root = pace_network::standin::data_root()?;
    let host = root.join("host");
    let key = host.join("device-key.pem");
    let fleet = pace_network::fleet::FleetDir::default_path()?;
    if remove {
        // From wherever the owner's account kept it: its file, or the
        // store the note names.
        let _ = pace_network::keystore::forget(&key);
        return Ok(());
    }
    // A host's key is always kept where its holder can read it, so that
    // it can be handed on here (`pace_network::KeyUse::Host`).
    let key = match pace_network::keystore::load(&key, pace_network::KeyUse::Host)
        .context("this account's host key could not be opened to hand it over")?
    {
        Some(opened) => Some(pace_network::keystore::pem_of(&opened.pkcs8.context(
            "this account's host key is held where it cannot be read, so it cannot be \
             handed to the service",
        )?)),
        None => None,
    };
    let bundle = Bundle {
        key,
        fleet: PACE_FILES
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), plain(&fleet.join(name))?)))
            .collect(),
        tailnet: None,
    };
    std::io::stdout().write_all(&serde_json::to_vec(&bundle)?)?;
    Ok(())
}

/// `pace-host service hand-over --audit`, as the owner: prints the owner's
/// audit log, so that the service goes on with the same chain. With
/// `remove`, deletes it: it is the service's now.
pub fn hand_over_audit(remove: bool) -> anyhow::Result<()> {
    let path = pace_network::standin::data_root()?.join("host").join(AUDIT);
    if remove {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("cannot delete {}", path.display()))
            }
            _ => Ok(()),
        };
    }
    match std::fs::File::open(&path) {
        Ok(mut file) => {
            std::io::copy(&mut file, &mut std::io::stdout().lock())
                .with_context(|| format!("cannot read {}", path.display()))?;
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Brings the owner's audit log into the folder being built for the
/// service, so one log and one chain go on. Whether there was one.
fn audit_in(owner: &Account, into: &Path, uid: u32, gid: u32) -> anyhow::Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut child = as_account(owner, &["service", "hand-over", "--audit"])?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the audit log's hand-over as the owner")?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(into)
        .with_context(|| format!("cannot write {}", into.display()))?;
    let copied = std::io::copy(
        &mut child.stdout.take().expect("piped").take(MAX_AUDIT + 1),
        &mut file,
    )?;
    let status = child.wait()?;
    anyhow::ensure!(status.success(), "the audit log's hand-over failed");
    anyhow::ensure!(copied <= MAX_AUDIT, "the audit log is larger than 1 GB");
    if copied == 0 {
        std::fs::remove_file(into)?;
        return Ok(false);
    }
    std::os::unix::fs::chown(into, Some(uid), Some(gid))
        .with_context(|| format!("cannot give away {}", into.display()))?;
    Ok(true)
}

/// Hands the service's audit log to its owner, before anything else moves,
/// so a failure here leaves the service as it was. Whether there was one.
fn audit_back(owner: &Account, log: &Path, uid: u32) -> anyhow::Result<bool> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let meta = match std::fs::symlink_metadata(log) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", log.display())),
    };
    // The service's own plain file, or it is not this log.
    anyhow::ensure!(
        meta.file_type().is_file() && meta.uid() == uid && meta.nlink() == 1,
        "{} isn't the service's own file",
        log.display()
    );
    anyhow::ensure!(meta.len() <= MAX_AUDIT, "the audit log is larger than 1 GB");
    if meta.len() == 0 {
        return Ok(false);
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(log)
        .with_context(|| format!("cannot read {}", log.display()))?;
    let mut child = as_account(owner, &["service", "take-back", "--audit"])?
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the audit log's hand-back as the owner")?;
    let copied = std::io::copy(&mut file, &mut child.stdin.take().expect("piped"));
    let status = child.wait()?;
    copied.context("cannot hand the audit log back")?;
    anyhow::ensure!(
        status.success(),
        "{} couldn't keep the audit log",
        owner.name
    );
    Ok(true)
}

/// The number of the last entry in the audit log at `path`.
fn last_seq(path: &Path) -> u64 {
    use std::io::BufRead;
    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };
    std::io::BufReader::new(file)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str::<pace_network::witness::Line>(&line).ok())
        .map(|line| line.entry.seq)
        .last()
        .unwrap_or(0)
}

/// `pace-host service take-back --audit`, as the owner: keeps the log the
/// service wrote as this host's. A log already here (from an install that
/// left it behind) is kept beside it, and whichever goes further is the
/// one the host goes on with: a log that ends below what a witness holds
/// reads as lines cut from it.
pub fn take_back_audit() -> anyhow::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let host = pace_network::standin::data_root()?.join("host");
    std::fs::create_dir_all(&host).with_context(|| format!("cannot create {}", host.display()))?;
    let path = host.join(AUDIT);
    let incoming = host.join("audit.jsonl.incoming");
    let _ = std::fs::remove_file(&incoming);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&incoming)
        .with_context(|| format!("cannot write {}", incoming.display()))?;
    let copied = std::io::copy(&mut std::io::stdin().lock().take(MAX_AUDIT + 1), &mut file);
    drop(file);
    let kept = copied.map_err(anyhow::Error::from).and_then(|n| {
        anyhow::ensure!(n <= MAX_AUDIT, "the audit log is larger than 1 GB");
        if std::fs::symlink_metadata(&path).is_err() {
            std::fs::rename(&incoming, &path)?;
        } else if last_seq(&incoming) > last_seq(&path) {
            std::fs::rename(&path, host.join("audit.jsonl.before-system-service"))?;
            std::fs::rename(&incoming, &path)?;
        } else {
            std::fs::rename(&incoming, host.join("audit.jsonl.from-system-service"))?;
        }
        Ok(())
    });
    if kept.is_err() {
        let _ = std::fs::remove_file(&incoming);
    }
    kept
}

/// `pace-host service hand-over --tailnet`, as the owner: stops the node
/// of the owner's folder, so that two copies of one device never run, and
/// prints its identity. With `remove`, deletes it: it is the service's now.
/// Prints nothing for a node that was never signed in, or an owner who
/// chose the Tailscale app.
pub fn hand_over_tailnet(remove: bool) -> anyhow::Result<()> {
    use pace_network::tailnet::{Settings, Use};
    let home = pace_network::standin::data_root()?.join(pace_network::machine::TAILNET);
    pace_network::node::quit_blocking(&home)
        .context("the built-in Tailscale of this account would not stop")?;
    if remove {
        let state = home.join("state");
        if std::fs::symlink_metadata(&state).is_ok() {
            std::fs::remove_dir_all(&state)
                .with_context(|| format!("cannot delete {}", state.display()))?;
        }
        return Ok(());
    }
    if Settings::load(&home).choice == Use::App {
        return Ok(());
    }
    let Some(state) = plain(&home.join(TAILNET_STATE)) else {
        return Ok(());
    };
    let identity = TailnetIdentity {
        state,
        settings: plain(&home.join(TAILNET_SETTINGS)),
    };
    std::io::stdout().write_all(&serde_json::to_vec(&identity)?)?;
    Ok(())
}

/// Asks a process running as the owner for their node's identity.
fn owners_tailnet(account: &Account) -> anyhow::Result<Option<TailnetIdentity>> {
    let mut child = as_account(account, &["service", "hand-over", "--tailnet"])?
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("cannot start the hand-over of the built-in Tailscale as the owner")?;
    let mut text = Vec::new();
    child
        .stdout
        .take()
        .expect("piped")
        .take(MAX_BUNDLE + 1)
        .read_to_end(&mut text)?;
    let status = child.wait()?;
    anyhow::ensure!(
        status.success(),
        "the hand-over of the built-in Tailscale as {} failed",
        account.name
    );
    if text.is_empty() {
        return Ok(None);
    }
    anyhow::ensure!(
        text.len() as u64 <= MAX_BUNDLE,
        "{}'s built-in Tailscale holds more than an identity",
        account.name
    );
    serde_json::from_slice(&text)
        .map(Some)
        .context("the built-in Tailscale's identity cannot be read")
}

/// Keeps `identity` in the tailnet folder under `state`, as whoever runs
/// this: only what that folder's own account made is ever written through.
/// Says whether it was kept. A node that is there already stays.
fn keep_tailnet(state: &Path, identity: &TailnetIdentity) -> anyhow::Result<bool> {
    use std::os::unix::fs::DirBuilderExt;
    let home = state.join(pace_network::machine::TAILNET);
    for dir in [home.clone(), home.join("state")] {
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).with_context(|| format!("cannot create {}", dir.display())),
        }
        let meta = std::fs::symlink_metadata(&dir)?;
        anyhow::ensure!(meta.is_dir(), "{} is not a folder", dir.display());
    }
    match write_new(&home.join(TAILNET_STATE), &identity.state) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(e) => return Err(e).context("cannot keep the built-in Tailscale's identity"),
    }
    // The node comes back at its own control server, under its own name.
    // A choice already made in this folder stays.
    if let Some(text) = &identity.settings {
        use pace_network::tailnet::Settings;
        let came: Settings = serde_json::from_str(text).unwrap_or_default();
        let path = home.join(TAILNET_SETTINGS);
        let mut settings = if path.is_file() {
            Settings::load(&home)
        } else {
            Settings {
                choice: came.choice,
                ..Settings::default()
            }
        };
        settings.control_url = came.control_url;
        settings.hostname = came.hostname;
        // Written whole beside it and moved into place, so that a failure
        // leaves the settings that were there. The identity written above
        // goes with it: this is all or nothing.
        let temp = path.with_extension("json.new");
        let _ = std::fs::remove_file(&temp);
        let kept = serde_json::to_string_pretty(&settings)
            .map_err(anyhow::Error::from)
            .and_then(|text| Ok(write_new(&temp, &text)?))
            .and_then(|()| Ok(std::fs::rename(&temp, &path)?));
        if let Err(e) = kept {
            let _ = std::fs::remove_file(&temp);
            let _ = std::fs::remove_file(home.join(TAILNET_STATE));
            return Err(e.context("cannot keep the built-in Tailscale's settings"));
        }
    }
    Ok(true)
}

/// `pace-host service take-tailnet`, as the service's account: keeps the
/// identity on standard input in its own folder. Exits 3 when it already
/// holds one, which stays.
pub fn take_tailnet() -> anyhow::Result<()> {
    let mut text = Vec::new();
    std::io::stdin().take(MAX_BUNDLE).read_to_end(&mut text)?;
    let identity: TailnetIdentity =
        serde_json::from_slice(&text).context("cannot read the identity handed over")?;
    if !keep_tailnet(&Places::system().state(), &identity)? {
        std::process::exit(3);
    }
    Ok(())
}

/// Gives the service `identity`. On Linux it is written by the service's
/// own account, since root does not write in a folder that account owns.
/// Says whether the service took it.
fn give_service_tailnet(places: &Places, identity: &TailnetIdentity) -> anyhow::Result<bool> {
    #[cfg(target_os = "linux")]
    {
        let (uid, gid) = platform::service_account()?;
        let account = Account {
            name: ACCOUNT.to_owned(),
            uid,
            gid,
            home: places.state(),
        };
        let mut child = as_account(&account, &["service", "take-tailnet"])?
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .context("cannot hand the built-in Tailscale to the service's account")?;
        child
            .stdin
            .take()
            .expect("piped")
            .write_all(&serde_json::to_vec(identity)?)?;
        let status = child.wait()?;
        match status.code() {
            Some(0) => Ok(true),
            Some(3) => Ok(false),
            _ => anyhow::bail!("the service's account could not keep the built-in Tailscale"),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        keep_tailnet(&places.state(), identity)
    }
}

/// The identity the service holds, to give back: its own plain files.
fn service_tailnet_identity(state: &Path, uid: u32) -> Option<TailnetIdentity> {
    let home = state.join(pace_network::machine::TAILNET);
    Some(TailnetIdentity {
        state: plain_of(&home.join(TAILNET_STATE), uid)?,
        settings: plain_of(&home.join(TAILNET_SETTINGS), uid),
    })
}

/// Writes `text` to a new file only the owner can read. Refuses a name
/// that is already there (a file, or a link to one).
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.write_all(text.as_bytes())
}

/// `pace-host service take-back`, as the owner: reads a bundle from
/// standard input and puts the host's key back in the
/// owner's folder, where a host that runs as the owner keeps them. Says
/// what it did, in a sentence, on standard output.
pub fn take_back() -> anyhow::Result<()> {
    let mut text = Vec::new();
    std::io::stdin().take(MAX_BUNDLE).read_to_end(&mut text)?;
    let bundle: Bundle =
        serde_json::from_slice(&text).context("cannot read what was handed back")?;
    let host = pace_network::standin::data_root()?.join("host");
    std::fs::create_dir_all(&host).with_context(|| format!("cannot create {}", host.display()))?;
    let mut said = Vec::new();
    // What this wrote, taken away again if a later step fails: the service
    // still holds all of it then, and goes on as it was.
    let mut wrote = Vec::new();
    let result = (|| -> anyhow::Result<()> {
        if let Some(text) = &bundle.key {
            let name = "device-key.pem";
            let path = host.join(name);
            // A key made since, kept in a store, has no file under this
            // name: it counts as being there all the same.
            let written = if pace_network::keystore::exists(&path) {
                Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists))
            } else {
                write_new(&path, text)
            };
            match written {
                Ok(()) => {
                    said.push(format!("put {} back", path.display()));
                    wrote.push(path);
                }
                // Something is there already (a key made since): it is left
                // alone, and what the service held is kept beside it.
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let beside = host.join(format!("{name}.from-system-service"));
                    let _ = std::fs::remove_file(&beside);
                    write_new(&beside, text)
                        .with_context(|| format!("cannot write {}", beside.display()))?;
                    said.push(format!(
                        "{} is already there, so what the service held is beside it as {}",
                        path.display(),
                        beside.display()
                    ));
                    wrote.push(beside);
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot write {}", path.display()));
                }
            }
        }
        if let Some(identity) = &bundle.tailnet {
            let root = pace_network::standin::data_root()?;
            said.push(if keep_tailnet(&root, identity)? {
                "put this computer's Tailscale device back, with the same name and address"
                    .to_owned()
            } else {
                "kept the built-in Tailscale identity already in this account's folder".to_owned()
            });
        }
        Ok(())
    })();
    if let Err(e) = result {
        for path in wrote {
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    println!("{}", said.join("; "));
    Ok(())
}

#[cfg(target_os = "linux")]
fn run(program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    if !out.status.success() {
        bail!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Makes `path` a folder that belongs to `uid` and that nobody else may
/// enter.
fn private_dir(path: &Path, uid: u32, gid: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, chown};
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    chown(path, Some(uid), Some(gid))
        .with_context(|| format!("cannot give away {}", path.display()))
}

fn private_file(path: &Path, text: &str, uid: u32, gid: u32) -> anyhow::Result<()> {
    write_new(path, text).with_context(|| format!("cannot write {}", path.display()))?;
    std::os::unix::fs::chown(path, Some(uid), Some(gid))
        .with_context(|| format!("cannot give away {}", path.display()))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `pace share on --system`: see the module's notes.
pub fn install(named: Option<&str>) -> anyhow::Result<()> {
    ensure_root("installing the system service")?;
    let places = Places::system();
    let own = std::env::current_exe().context("cannot find this program's own path")?;
    // (On a Mac the copy the service runs; here it is only checked.)
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    let exe = platform::program(&own)?;
    let owner = owner(named)?;
    if let Some(marker) = places.read_marker() {
        anyhow::ensure!(
            marker.owner_uid == owner.uid,
            "the system service is already installed here for {}. Remove it first \
             (`pace share off`), then install it for {}",
            marker.owner,
            owner.name
        );
    }
    let (service_uid, service_gid) = platform::service_account()?;

    let state = places.state();
    let fresh = !service_holds_key(&places);
    // The owner's key and fleet are read before their host is stopped: a
    // key that cannot be opened ends the install with their sharing as it
    // was, not stopped.
    let handed = if fresh {
        Some(ask_owner(&owner)?)
    } else {
        None
    };
    // The owner's host as it is now: stopped, so that its key can move.
    let mut said = Vec::new();
    said.extend(platform::stop_owner_host(&owner));
    // Their built-in Tailscale, if they signed it in: the computer's one
    // device on the tailnet, which moves as the key does.
    let tailnet = owners_tailnet(&owner)?;
    let mut audit_moved = false;
    let (fingerprint, fleet_id, next_key) = if let Some(bundle) = handed {
        // None yet is fine: the service makes its own, and joins a fleet
        // with an administrator's approval (`pace join --share`).
        let key = bundle.key.as_deref();
        let identity = key
            .map(pace_network::Identity::from_pem)
            .transpose()
            .context("the owner's host key cannot be read")?;
        // Built beside its place while it is still root's alone, then
        // given to the service's account and moved in.
        let building = state.with_extension("new");
        let _ = std::fs::remove_dir_all(&building);
        private_dir(&building, 0, 0)?;
        private_dir(&building.join("host"), service_uid, service_gid)?;
        private_dir(&building.join("fleet"), service_uid, service_gid)?;
        // The log goes with the key, so one chain goes on. A log that
        // can't come stays with its owner, and the service starts its own.
        audit_moved = match audit_in(
            &owner,
            &building.join("host").join(AUDIT),
            service_uid,
            service_gid,
        ) {
            Ok(moved) => moved,
            Err(e) => {
                let _ = std::fs::remove_file(building.join("host").join(AUDIT));
                said.push(format!(
                    "This computer's audit log stayed in {}'s folder ({e:#}). The service starts \
                     a log of its own.",
                    owner.name
                ));
                false
            }
        };
        for (name, text) in &bundle.fleet {
            if PACE_FILES.contains(&name.as_str()) {
                private_file(
                    &building.join("fleet").join(name),
                    text,
                    service_uid,
                    service_gid,
                )?;
            }
        }
        // What was handed over is checked as a host checks it: a roster
        // its root key did not sign is not pinned.
        let pinned = pace_network::fleet::FleetDir::new(building.join("fleet"))
            .load()
            .context(
                "the owner's fleet does not check out (its roster is not signed by its root \
                 key), so nothing was installed",
            )?;
        let fleet_id = pinned.as_ref().map(|f| f.id());
        // A program running as the owner could have copied this key. A
        // new one takes over once an admin device signs it in; while no
        // roster names the old one it is simply replaced.
        let replacement = pace_network::Identity::generate()?;
        let new_pem = replacement
            .private_pem()
            .context("a new key could not be read back")?;
        let listed = key.zip(identity.as_ref()).filter(|(_, identity)| {
            pinned
                .as_ref()
                .is_some_and(|f| f.roster.trusts_host(&identity.fingerprint()))
        });
        let (serving, serving_key, next_key) = if let Some((key, identity)) = listed {
            private_file(
                &building.join("host").join(crate::hostkey::NEXT),
                &new_pem,
                service_uid,
                service_gid,
            )?;
            said.push(format!(
                "Made this computer a new key ({}). Until an admin device approves it, a copy of \
                 the old one still works: on an admin device, press Approve New Key on the Fleet \
                 page, or run `pace rekey`.",
                replacement.fingerprint()
            ));
            (
                key,
                identity.fingerprint(),
                Some(replacement.fingerprint().to_string()),
            )
        } else {
            (new_pem.as_str(), replacement.fingerprint(), None)
        };
        private_file(
            &building.join("host/device-key.pem"),
            serving,
            service_uid,
            service_gid,
        )?;
        match &pinned {
            Some(f) => {
                let viewers: Vec<&str> = f
                    .roster
                    .members
                    .iter()
                    .filter(|m| m.viewer.is_some())
                    .map(|m| m.name.as_str())
                    .collect();
                said.push(format!(
                    "Pinned fleet {} (roster version {}). Its devices may see this computer's \
                     sign-in screen: {}. Only a roster that fleet's root key signed changes \
                     that from now on.",
                    f.id(),
                    f.roster.version,
                    if viewers.is_empty() {
                        "none yet".to_owned()
                    } else {
                        viewers.join(", ")
                    }
                ));
            }
            None => said.push(
                "This computer is not in a fleet yet, so no device may see its sign-in screen \
                 until it joins one."
                    .to_owned(),
            ),
        }
        // The owner's copy of Cisco's OpenH264 comes along, if they have
        // one: the service cannot read their folder, and a computer that
        // encoded in software before this must still be able to.
        if let Some((name, bytes)) = owners_library(&owner) {
            private_dir(&building.join("lib"), service_uid, service_gid)?;
            let file = building.join("lib").join(name);
            std::fs::write(&file, &bytes)
                .with_context(|| format!("cannot write {}", file.display()))?;
            std::os::unix::fs::chown(&file, Some(service_uid), Some(service_gid))?;
            said.push(
                "Gave the service its own copy of Cisco's OpenH264, checked to be the file \
                 Cisco published: it encodes with it where no GPU encoder will start for \
                 its account."
                    .to_owned(),
            );
        }
        std::os::unix::fs::chown(&building, Some(service_uid), Some(service_gid))?;
        if state.exists() {
            let aside = state.with_extension(format!("old-{}", now()));
            std::fs::rename(&state, &aside)
                .with_context(|| format!("cannot set {} aside", state.display()))?;
            said.push(format!(
                "A folder was already at {}: set aside as {}.",
                state.display(),
                aside.display()
            ));
        }
        std::fs::rename(&building, &state)
            .with_context(|| format!("cannot move the service's folder to {}", state.display()))?;
        // A Mac's service runs as root; elsewhere as an account of its own.
        let reader = if cfg!(target_os = "macos") {
            "only root".to_owned()
        } else {
            format!("only the service's own account ({ACCOUNT})")
        };
        said.insert(
            0,
            if key.is_some() {
                format!(
                    "Moved this computer's host key from {}'s folder to {}, which {reader} can \
                     read.",
                    owner.name,
                    state.display()
                )
            } else {
                format!(
                    "Made this computer a host key in {}, which {reader} can read.",
                    state.display()
                )
            },
        );
        (serving_key.to_string(), fleet_id, next_key)
    } else {
        let marker = places.read_marker().context(
            "the service's folder holds a key but there is no record of whose computer this \
             is. Remove it (`pace share off`) and install again",
        )?;
        said.push(format!(
            "The service's folder at {} was already there: kept as it is.",
            state.display()
        ));
        (marker.host_key, marker.fleet, marker.next_key)
    };

    // The record of whose computer this is: root's to write, anyone's to
    // read.
    let marker = Marker {
        owner_uid: owner.uid,
        owner: owner.name.clone(),
        host_key: fingerprint,
        fleet: fleet_id,
        installed: now(),
        next_key,
    };
    let path = places.marker();
    let dir = path.parent().expect("the marker has a folder");
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let temp = path.with_extension("new");
    let _ = std::fs::remove_file(&temp);
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&temp)
            .with_context(|| format!("cannot write {}", temp.display()))?;
        file.write_all(&serde_json::to_vec_pretty(&marker)?)?;
    }
    std::fs::rename(&temp, &path)?;
    // The owner's programs read the marker from here on, and go through
    // the service's door. Its copy goes only once the service has its own.
    if let Some(identity) = &tailnet {
        if give_service_tailnet(&places, identity)? {
            let removed = as_account(&owner, &["service", "hand-over", "--tailnet", "--remove"])?
                .stdin(Stdio::null())
                .status();
            said.push(if removed.is_ok_and(|s| s.success()) {
                format!(
                    "Moved this computer's Tailscale device from {}'s folder to the service's: \
                     the same device, name and address, signed in with nobody at the computer.",
                    owner.name
                )
            } else {
                format!(
                    "The service holds this computer's Tailscale device, but the copy in {}'s \
                     folder could not be removed: delete tailnet/state in their Pace Remote \
                     folder, so that two copies never run.",
                    owner.name
                )
            });
        } else {
            said.push(format!(
                "The service already holds a Tailscale device, so the one in {}'s folder was \
                 left there, unused.",
                owner.name
            ));
        }
    }
    // Only now that the service holds the key is the owner's copy
    // removed.
    if fresh {
        let removed = as_account(&owner, &["service", "hand-over", "--remove"])?.status();
        if !removed.is_ok_and(|s| s.success()) {
            said.push(format!(
                "The copy of the key in {}'s folder could not be removed: delete \
                 host/device-key.pem in their Pace Remote folder.",
                owner.name
            ));
        }
    }
    if audit_moved {
        let removed =
            as_account(&owner, &["service", "hand-over", "--audit", "--remove"])?.status();
        if !removed.is_ok_and(|s| s.success()) {
            said.push(format!(
                "The service holds this computer's audit log, but the copy in {}'s folder could \
                 not be removed: delete host/audit.jsonl in their Pace Remote folder.",
                owner.name
            ));
        }
    }
    said.extend(platform::turn_on(
        &places,
        &owner,
        service_uid,
        service_gid,
    )?);
    for line in said {
        println!("{line}");
    }
    // What the service will be able to read of this computer's screens,
    // said now, on this graphics driver, rather than found out at the
    // sign-in screen.
    #[cfg(target_os = "linux")]
    if let Ok(out) = Command::new(&exe).arg("console").output() {
        println!("What it can read of this computer's screens now:");
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            println!("  {line}");
        }
        if !out.status.success() {
            println!(
                "A screen that cannot be read cannot be shown. If the display is only \
                 asleep, that is all this is; if it is the graphics driver, shells and files \
                 still work, and `sudo pace share off` goes back to sharing \
                 after sign-in."
            );
        }
    }
    println!("Check it: pace share. Turn it off: sudo pace share off.");
    Ok(())
}

/// Gives the service's host key and Tailscale identity back to its owner,
/// as the owner, from the program that is still in place. Says what it did;
/// `None` when the service holds nothing to give back.
fn hand_back(
    places: &Places,
    state: &Path,
    marker: Option<&Marker>,
) -> anyhow::Result<Option<String>> {
    let Some(marker) = marker else {
        return Ok(None);
    };
    let uid = platform::service_account()?.0;
    let text = key_to_give_back(places, uid).map_err(|why| {
        anyhow::anyhow!(
            "the service's host key could not be opened to give it back ({why}). Nothing was \
             deleted: run this again with --delete-data to delete it"
        )
    })?;
    let tailnet = service_tailnet_identity(state, uid);
    // What is there and cannot be read is not nothing: the folder is
    // deleted after this, and it would go with it.
    anyhow::ensure!(
        text.is_some() || !service_holds_key(places),
        "the service's host key could not be opened to give it back. Nothing was deleted: \
         run this again with --delete-data to delete it"
    );
    let node_state = state
        .join(pace_network::machine::TAILNET)
        .join(TAILNET_STATE);
    anyhow::ensure!(
        tailnet.is_some() || std::fs::symlink_metadata(&node_state).is_err(),
        "the service's Tailscale identity could not be read to give it back. Nothing was \
         deleted: run this again with --delete-data to delete it"
    );
    let log = state.join("host").join(AUDIT);
    let has_log = std::fs::symlink_metadata(&log).is_ok_and(|meta| meta.len() > 0);
    if text.is_none() && tailnet.is_none() && !has_log {
        return Ok(None);
    }
    let owner = account_of(marker.owner_uid).with_context(|| {
        format!(
            "the account the service was installed for (user {}) is gone, so its key has \
             nowhere to go back to. Nothing was deleted: run this again with --delete-data to \
             delete it",
            marker.owner_uid
        )
    })?;
    // Before the key: a log that can't go back stops this with nothing
    // moved yet.
    let carried = audit_back(&owner, &log, uid).context(
        "the service's audit log could not be given back. Nothing was deleted: run this again \
         with --delete-data to delete it",
    )?;
    if text.is_none() && tailnet.is_none() {
        return Ok(
            carried.then(|| format!("Gave this computer's audit log back to {}.", owner.name))
        );
    }
    let bundle = Bundle {
        key: text,
        fleet: BTreeMap::new(),
        tailnet,
    };
    let done = give_owner(&owner, &bundle)?;
    Ok(Some(format!(
        "Gave this computer's host key{} back to {}: {done}. It is still in your fleet.",
        if carried { " and audit log" } else { "" },
        owner.name
    )))
}

/// `pace share off`, as root, when the system service is installed: stops
/// it, puts the host's key back in its owner's folder (or deletes it, with
/// `delete_data`), and only then removes the service and its programs. The
/// hand-back runs from those programs. If it fails nothing has been removed,
/// and the service is started again.
pub fn uninstall(delete_data: bool) -> anyhow::Result<()> {
    ensure_root("removing the system service")?;
    let places = Places::system();
    let marker = places.read_marker();
    let state = places.state();
    let mut said = platform::stop(marker.as_ref());
    // Its node outlives it by moments where the system does not end it with
    // the service. It stops before its identity moves: two running copies
    // of one device must never exist.
    let stopped = pace_network::node::quit_blocking(&places.tailnet());
    if delete_data {
        if let Err(e) = stopped {
            said.push(format!("The service's Tailscale did not stop: {e}"));
        }
        said.push(
            "Deleted this computer's host key, the fleet the service had pinned and its \
             built-in Tailscale identity. If it had one, the device stays listed in your \
             tailnet's admin console until you remove it there."
                .to_owned(),
        );
    } else {
        let handed = stopped
            .context("the service's Tailscale did not stop, so its identity cannot move")
            .and_then(|()| hand_back(&places, &state, marker.as_ref()));
        match handed {
            Ok(line) => said.extend(line),
            Err(e) => {
                let again = match platform::start_again(marker.as_ref()) {
                    Ok(()) => "The system service is running again, as it was.".to_owned(),
                    Err(back) => format!(
                        "The system service is still installed, and did not start again \
                         ({back:#}): `sudo pace share on --system` starts it."
                    ),
                };
                return Err(e.context(format!(
                    "the system service was not turned off, and nothing was removed: this \
                     computer's key and Tailscale identity are still the service's. {again}"
                )));
            }
        }
    }
    // The owner's kept shells are held by a process of the owner's own,
    // apart from the helper that was just stopped: ended as the owner,
    // who alone may reach it.
    if let Some(owner) = marker.as_ref().and_then(|m| account_of(m.owner_uid)) {
        let ended = as_account(&owner, &["shells", "--end"]).and_then(|mut cmd| {
            let runtime = format!("/run/user/{}", owner.uid);
            if Path::new(&runtime).is_dir() {
                cmd.env("XDG_RUNTIME_DIR", runtime);
            }
            Ok(cmd.stdin(Stdio::null()).stderr(Stdio::null()).output()?)
        });
        if ended.is_ok_and(|out| out.status.success() && !out.stdout.is_empty()) {
            said.push(format!("Ended {}'s kept shells.", owner.name));
        }
    }
    // Last: the programs everything above ran from.
    said.extend(platform::remove(&places, marker.as_ref()));
    if state.exists() {
        std::fs::remove_dir_all(&state)
            .with_context(|| format!("cannot delete {}", state.display()))?;
    }
    let _ = std::fs::remove_file(places.marker());
    if let Some(dir) = places.marker().parent() {
        let _ = std::fs::remove_dir(dir);
    }
    for line in said {
        println!("{line}");
    }
    println!(
        "The system service is off. To share this computer again once you are signed in, as \
         before: Share This Computer in the app, or `pace share on` as yourself."
    );
    Ok(())
}

/// What `service status`, `doctor` and the app say about the system
/// service.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub owner: String,
    pub host_key: String,
    /// Whether the service is running.
    pub running: bool,
    /// Whether the owner's helper answers.
    pub helper: bool,
    /// What the service last said about itself, if it has.
    pub said: Option<super::Said>,
}

impl Status {
    /// `pace share`, for the system service. Returns
    /// whether all of it is as it should be.
    pub fn print(&self) -> bool {
        println!(
            "System service: installed for {}, {}",
            self.owner,
            if self.running {
                "running"
            } else {
                "not running"
            }
        );
        println!("Host key: {}", self.host_key);
        match &self.said {
            Some(said) => {
                println!("Version: {}", said.version);
                println!("This computer's screen shows: {}", said.showing);
                match &said.screen {
                    Ok(how) => println!("The screen is read through: {how}"),
                    Err(why) => println!("The screen: {why}"),
                }
                match &said.encoder {
                    Some(line) => println!("The encoder, at the last connection: {line}"),
                    None => println!(
                        "The encoder: chosen when a viewer connects; none has since the \
                         service started"
                    ),
                }
                if let Some(Err(why)) = &said.software {
                    println!(
                        "No software encoder for the service: {why}. It keeps a copy of its \
                         own, apart from yours: sudo pace share openh264 install"
                    );
                }
            }
            None => println!("The service has not said how it is doing yet."),
        }
        println!(
            "{}'s helper (shells, files, clipboard, sound): {}",
            self.owner,
            if self.helper {
                "running"
            } else if cfg!(target_os = "macos") {
                "not answering. It starts when that account signs in; its log is \
                 /Library/Logs/Pace Remote/helper.log"
            } else {
                "not answering. It starts with the computer; as that account, `systemctl \
                 --user status pace-host-helper.service` says why it has not"
            }
        );
        if cfg!(target_os = "linux") {
            println!("Logs: journalctl -u {SERVICE_UNIT} -u {KEEPER_UNIT}");
            println!("Check what it can read of the screen: sudo pace doctor console");
        } else if cfg!(target_os = "macos") {
            println!("Logs: /Library/Logs/Pace Remote/host.log and helper.log");
        }
        println!("Turn it off: sudo pace share off");
        self.running && self.helper
    }
}

/// The system service's state, when it is installed.
pub fn status() -> Option<Status> {
    let places = Places::system();
    let marker = places.read_marker()?;
    let said: Option<super::Said> = std::fs::read(places.status())
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Some(Status {
        owner: marker.owner.clone(),
        // The key it answers with, as it says; the install's record until
        // it has said, which a `pace rekey` leaves behind.
        host_key: said
            .as_ref()
            .and_then(|s| s.host_key.clone())
            .unwrap_or_else(|| marker.host_key.clone()),
        running: platform::running(),
        helper: said.as_ref().is_some_and(|s| s.helper),
        said,
    })
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(target_os = "macos")]
mod platform {
    pub use super::super::mac::{
        program, remove, running, service_account, start_again, stop, stop_owner_host, turn_on,
    };
}
