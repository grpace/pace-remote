//! Keeping a trial run off a person's own Pace Remote.
//!
//! Every program falls back to things that belong to whoever runs it: the
//! data folder under their home, their tailnet address, the desktop they
//! are sitting at. That is right for a user and wrong for a trial on a
//! development machine, where one forgotten `--data-dir` starts a host on
//! the owner's real device key.
//!
//! A shell that only ever means stand-in machines sets
//! `PACE_STANDIN_ONLY` (`scripts/standin.sh` does, and so should an AI
//! agent's shell). Under it a program takes none of those by default:
//!
//! - the default data folder is used only when it holds a file named
//!   `stand-in`, which says it is a stand-in machine's (the home folder
//!   was pointed somewhere else on purpose);
//! - a host listens, and shares a display, only where it was told to.
//!
//! The variable can only take away. A program run without it behaves as
//! it always did, and one run with it does nothing the same program would
//! not do without it, so it is no way into anything and a release reads
//! it like any other build.

use std::path::{Path, PathBuf};

/// The environment variable: any non-empty value turns the guard on.
pub const VARIABLE: &str = "PACE_STANDIN_ONLY";

/// The file that marks a default data folder as a stand-in machine's.
pub const MARKER: &str = "stand-in";

/// Why a program would not fall back to something of the user's own.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("can't find a data directory; pass --data-dir")]
    NoDataDir,
    #[error(
        "{VARIABLE} is set, so this will not use your own Pace Remote folder, {0}. Name a \
         stand-in machine's folders instead (--data-dir, and --fleet-dir for pace-host and \
         pace-viewer), or run it as one of the machines `scripts/standin.sh up` makes: \
         `scripts/standin.sh as studio <command>`"
    )]
    OwnData(PathBuf),
    #[error(
        "this account's Pace Remote folder, {}, is marked as a stand-in machine's (it holds \
         a file named `{MARKER}`), so this won't {what}. Delete that file if this is your own \
         Pace Remote",
        root.display()
    )]
    StandInHere { root: PathBuf, what: &'static str },
    #[error("{VARIABLE} is set, so this won't {what}. {how}")]
    Unnamed {
        what: &'static str,
        how: &'static str,
    },
}

/// Whether this process was told to keep to stand-in machines.
pub fn only() -> bool {
    std::env::var_os(VARIABLE).is_some_and(|v| !v.is_empty())
}

/// The folder the programs keep their data in when none is named:
/// `pace-remote` in the user's local data directory (never the roaming
/// one: a private key must not be copied to every machine a Windows user
/// signs in to). Refused under the guard unless the folder is marked as a
/// stand-in's.
pub fn data_root() -> Result<PathBuf, Refused> {
    let root = dirs::data_local_dir()
        .ok_or(Refused::NoDataDir)?
        .join("pace-remote");
    check_root(root, only())
}

fn check_root(root: PathBuf, only: bool) -> Result<PathBuf, Refused> {
    if only && !root.join(MARKER).is_file() {
        return Err(Refused::OwnData(root));
    }
    Ok(root)
}

/// Whether this run may change a file of the person's own under the home
/// folder that is not Pace Remote's (an ssh_config, the launcher, another
/// program's settings): what a command checks first.
///
/// A default folder marked as a stand-in's may have them changed only
/// under a home that is not the account's own, guard or no guard: a
/// trial fleet made in a real account's own folder (a walk on a real
/// Mac, which its system service and its launch agents require) is then
/// still kept off that person's files when the app is opened from the
/// Dock or the Start menu, where no environment says "trial". Under the
/// guard, an unmarked folder never may.
pub fn own_files(what: &'static str, how: &'static str) -> Result<(), Refused> {
    let Some(local) = dirs::data_local_dir() else {
        return Err(Refused::NoDataDir);
    };
    let root = local.join("pace-remote");
    let marked = root.join(MARKER).is_file();
    let home = dirs::home_dir();
    let account = account_home();
    match may_change_home(only(), marked, home.as_deref(), account.as_deref()) {
        Ok(()) => Ok(()),
        Err(Why::Unmarked) => Err(Refused::Unnamed { what, how }),
        Err(Why::MarkedHere) => Err(Refused::StandInHere { root, what }),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Why {
    /// The guard is on and the folder is not a stand-in's.
    Unmarked,
    /// The folder is a stand-in's but the home is the account's own.
    MarkedHere,
}

/// The decision [`own_files`] makes. `home` is the home this process
/// would write under, `account` the account's own as the system records
/// it; either unknown counts as the same.
fn may_change_home(
    only: bool,
    marked: bool,
    home: Option<&Path>,
    account: Option<&Path>,
) -> Result<(), Why> {
    if marked {
        let own = match (home, account) {
            (Some(home), Some(account)) => same_place(home, account),
            _ => true,
        };
        return if own { Err(Why::MarkedHere) } else { Ok(()) };
    }
    if only {
        return Err(Why::Unmarked);
    }
    Ok(())
}

fn same_place(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// This account's home as the system records it, whatever `HOME` says.
#[cfg(unix)]
fn account_home() -> Option<PathBuf> {
    let mut buf = vec![0u8; 8192];
    // SAFETY: an all-zero passwd is valid as an out-parameter.
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: every pointer is valid for the call and `buf` is as long as
    // its length says; the strings the result points to live in `buf`,
    // which is read before it goes.
    let r = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut entry,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut found,
        )
    };
    if r != 0 || found.is_null() || entry.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir points at a NUL-terminated string in `buf`.
    let dir = unsafe { std::ffi::CStr::from_ptr(entry.pw_dir) };
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes())))
}

/// Windows' profile folder, which no variable moves: the home is always
/// the account's own there.
#[cfg(not(unix))]
fn account_home() -> Option<PathBuf> {
    dirs::home_dir()
}

/// Refuses, under the guard, a fallback that no folder can vouch for: the
/// tailnet address, the desktop this shell is on, the session's services.
/// `what` finishes "this will not …", and `how` says what to do instead.
pub fn named(what: &'static str, how: &'static str) -> Result<(), Refused> {
    if only() {
        return Err(Refused::Unnamed { what, how });
    }
    Ok(())
}

/// Marks `root` (a machine's `pace-remote` data folder) as a stand-in's.
pub fn mark(root: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(
        root.join(MARKER),
        "This folder belongs to a stand-in machine, made for trying Pace Remote on one computer.\n",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What may change the person's own files: a stand-in's folder only
    /// under a home that is not the account's own (guard or none), and
    /// under the guard nothing else.
    #[test]
    fn a_stand_in_folder_never_changes_the_accounts_own_home() {
        let own = Path::new("/home/someone");
        let elsewhere = Path::new("/home/someone/trial/laptop/home");
        let ok = |only, marked, home: &Path| may_change_home(only, marked, Some(home), Some(own));
        // The person's real fleet, no guard: as designed.
        assert_eq!(ok(false, false, own), Ok(()));
        // A trial fleet in the real account's folder, opened without the
        // guard (the app from the Dock): kept off.
        assert_eq!(ok(false, true, own), Err(Why::MarkedHere));
        assert_eq!(ok(true, true, own), Err(Why::MarkedHere));
        // A stand-in machine with a home of its own.
        assert_eq!(ok(true, true, elsewhere), Ok(()));
        assert_eq!(ok(false, true, elsewhere), Ok(()));
        // The guard with an unmarked folder.
        assert_eq!(ok(true, false, own), Err(Why::Unmarked));
        assert_eq!(ok(true, false, elsewhere), Err(Why::Unmarked));
        // A home the system can't name counts as the account's own.
        assert_eq!(
            may_change_home(false, true, Some(elsewhere), None),
            Err(Why::MarkedHere)
        );
    }

    /// The guard's one decision: under it, a default folder is used only
    /// when it is marked as a stand-in's; without it, always.
    #[test]
    fn only_a_marked_folder_is_used_under_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("pace-remote");
        assert!(check_root(root.clone(), false).is_ok());
        assert!(matches!(
            check_root(root.clone(), true),
            Err(Refused::OwnData(_))
        ));
        mark(&root).unwrap();
        assert_eq!(check_root(root.clone(), true).unwrap(), root);
    }
}
