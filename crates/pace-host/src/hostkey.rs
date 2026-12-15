//! The key a host answers with, when a system service holds it.
//!
//! A service that takes a computer's key over makes a new one beside it
//! (`device-key-next`), since a program running as the owner could have
//! copied the old one. It goes on answering with the old key, and shows the
//! new one in the fleet exchange, until an admin device signs the new one
//! in (`pace rekey`). That roster removes the old key, and the service
//! starts again with the new one. Which of the two it answers with is
//! always read from the roster, so a stop at any moment leaves it right.
//!
//! The same place keeps an administrator's approval to pair this computer
//! into a fleet from one of its owner's programs ([`allow_join`]).

use anyhow::Context;
use pace_network::{
    Fingerprint, Identity, KeyUse,
    fleet::{Fleet, FleetDir, claimed_root},
    keystore, rekey,
};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The new key's file, beside the key's own.
pub const NEXT: &str = "device-key-next.pem";

/// The administrator's approval to take a roster of another fleet, beside
/// the service's fleet folder.
const ALLOW: &str = "allow-pin.json";

/// The keys this process may be named by in a roster.
static MINE: Mutex<Vec<Fingerprint>> = Mutex::new(Vec::new());

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A key systemd opened for this service from a credential the TPM sealed
/// (`LoadCredentialEncrypted=`, Linux).
fn credential(name: &str) -> Option<anyhow::Result<Identity>> {
    let dir = PathBuf::from(std::env::var_os("CREDENTIALS_DIRECTORY")?);
    let pem = std::fs::read_to_string(dir.join(name)).ok()?;
    Some(
        Identity::from_tpm_credential(&pem)
            .with_context(|| format!("the credential {name} does not hold a key")),
    )
}

fn in_roster(fleet: &FleetDir, key: &Fingerprint) -> bool {
    fleet
        .load()
        .ok()
        .flatten()
        .is_some_and(|f| f.roster.trusts_host(key))
}

/// The key to answer with, of the two a service may hold: see the module's
/// notes. A host that is no service has one key, and this is plain loading.
pub fn open(path: &Path, fleet: &FleetDir, audit_log: &Path) -> anyhow::Result<Identity> {
    let sealed = credential("device-key").transpose()?;
    let from_credential = sealed.is_some();
    let current = match sealed {
        Some(key) => key,
        None => Identity::load_or_create_for(path, KeyUse::Host)?,
    };
    let next_path = path.with_file_name(NEXT);
    let next = match credential("device-key-next").transpose()? {
        Some(key) => Some(key),
        None => Identity::load_for(&next_path, KeyUse::Host)?,
    };
    let Some(next) = next else {
        *MINE.lock().unwrap_or_else(|e| e.into_inner()) = vec![current.fingerprint()];
        return Ok(current);
    };
    *MINE.lock().unwrap_or_else(|e| e.into_inner()) =
        vec![current.fingerprint(), next.fingerprint()];
    if in_roster(fleet, &next.fingerprint()) {
        // The log's lines so far are signed by the key going away: it
        // names that key, so they can still be checked.
        if let Err(e) = crate::audit::note_earlier_key(audit_log, &current.public()) {
            tracing::warn!("could not note this computer's earlier key in its audit log: {e}");
        }
        // The old key is out of the fleet. Where the keys are this
        // service's own files it goes for good; a sealed credential is an
        // administrator's to remove, and opens nothing now.
        if !from_credential {
            keystore::forget(path).context("cannot delete the key the fleet replaced")?;
            keystore::move_to(&next_path, path).context("cannot put the new key in place")?;
            let _ = std::fs::remove_file(next_path.with_extension("lock"));
        }
        tracing::info!(
            "answering with the key the fleet signed in: {}",
            next.fingerprint()
        );
        return Ok(next);
    }
    pace_network::exchange::offer_key_change(rekey::change(&current.fingerprint(), &next)?);
    tracing::warn!(
        "this computer has a new key ({}) that no admin device has approved yet, so a copy \
         of its old key still works. On an admin device, press Approve New Key on the \
         Fleet page, or run `pace rekey`",
        next.fingerprint()
    );
    let new = next.fingerprint();
    pace_network::fleet::on_roster_written(move |dir| {
        if in_roster(dir, &new) {
            tracing::info!("the fleet signed in this computer's new key: starting again with it");
            CHANGING.store(true, std::sync::atomic::Ordering::Relaxed);
            start_again();
        }
    });
    Ok(current)
}

/// The fleet just signed in this computer's new key, so the roster no
/// longer names the key this process still answers with, for the moment
/// before it starts again. That is not this computer being removed.
pub fn changing_key() -> bool {
    CHANGING.load(std::sync::atomic::Ordering::Relaxed)
}

static CHANGING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Ends this process in a moment, for the service manager to start it
/// again: what it serves, and as whom, follows from the key and the fleet
/// it starts with. The moment is for the exchange that brought the change
/// to finish.
fn start_again() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(1));
        crate::end(75);
    });
}

/// Takes `signed`, a roster of another fleet than the one held, when an
/// administrator approved joining one and it names this computer's key.
/// The approval is spent. `None` for anything else, a roster of the same
/// fleet above all: those are for `FleetDir::adopt`, which refuses an older
/// one.
pub fn take_first_roster(fleet: &FleetDir, signed: &str) -> Option<Fleet> {
    let allow = fleet.path().parent()?.join(ALLOW);
    let text = std::fs::read_to_string(&allow).ok()?;
    let until = serde_json::from_str::<serde_json::Value>(&text)
        .ok()?
        .get("until")?
        .as_u64()?;
    if until <= now() {
        let _ = std::fs::remove_file(&allow);
        return None;
    }
    let root = claimed_root(signed).ok()?;
    let roster = root.verify(signed).ok()?;
    if fleet.load().ok().flatten().is_some_and(|f| f.root == root) {
        return None;
    }
    let mine = MINE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !mine.iter().any(|key| roster.trusts_host(key)) {
        return None;
    }
    let taken = fleet.repin(signed).ok()?;
    let _ = std::fs::remove_file(&allow);
    tracing::info!(
        "joined fleet {} (roster version {}), as an administrator approved",
        taken.id(),
        taken.roster.version
    );
    // SSH and the rest were decided for the fleet it started with.
    start_again();
    Some(taken)
}

/// `pace-host service allow-join`, as an administrator: lets the viewing
/// key named pair this computer into a fleet for a few minutes. Leaves the
/// service's word where the owner's programs can read it.
pub fn allow_join(viewer: &str) -> anyhow::Result<()> {
    let viewer: Fingerprint = viewer
        .parse()
        .map_err(|_| anyhow::anyhow!("{viewer:?} is not a key's fingerprint"))?;
    let (key, fleet_home) = service_key()?;
    let until = now() + rekey::VOUCH_FOR;
    let vouch = rekey::vouch(&key, &viewer, until)?;
    let file = pace_network::machine::vouch_file()
        .context("this computer's host is not a system service")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    write_new(&file, &serde_json::to_string(&vouch)?)?;
    write_new(
        &fleet_home.join(ALLOW),
        &serde_json::json!({ "until": until }).to_string(),
    )?;
    println!(
        "This computer may be paired into a fleet from {viewer} for the next {} minutes.",
        rekey::VOUCH_FOR / 60
    );
    Ok(())
}

/// Replaces a file in a folder only the service and administrators write,
/// as a new one: never through a link left at its name.
fn write_new(path: &Path, text: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644).custom_flags(libc::O_NOFOLLOW);
    }
    options
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("cannot write {}", path.display()))
}

/// The key that speaks for this computer next (the new one, if it has
/// one), and the folder the service's fleet folder is in.
#[cfg(unix)]
fn service_key() -> anyhow::Result<(Identity, PathBuf)> {
    anyhow::ensure!(
        crate::system::my_uid() == 0,
        "this needs an administrator: run it with sudo"
    );
    let places = crate::system::Places::system();
    let pem = crate::system::install::key_that_speaks(&places)?;
    Ok((Identity::from_pem(&pem)?, places.state()))
}

#[cfg(windows)]
fn service_key() -> anyhow::Result<(Identity, PathBuf)> {
    anyhow::ensure!(
        crate::windows::desktop::is_elevated(),
        "this needs an administrator: run it from an administrator's prompt"
    );
    let machine = pace_network::machine::dir().context("this computer's host is not a service")?;
    let service = machine.join(pace_network::machine::SERVICE);
    let home = service.join(pace_network::machine::KEY);
    let key = match Identity::load_for(&home.join(NEXT), KeyUse::Host)? {
        Some(next) => next,
        None => Identity::load_for(&home.join("device-key.pem"), KeyUse::Host)?
            .context("the service holds no key")?,
    };
    Ok((key, service))
}
