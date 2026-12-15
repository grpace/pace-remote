//! What macOS has granted the host that is actually running.
//!
//! macOS grants Screen Recording and Accessibility per program, and a host
//! started by launchd is a program of its own. So `pace doctor`, run from
//! the app or a terminal, reads somebody else's grants when it asks about
//! itself. The running host writes down its own here, and the doctor reads
//! that instead.
//!
//! The host also keeps a note of the exact program it last asked for: macOS
//! puts its dialog up again each time a program without the grant asks, so
//! a supervisor restarting a host from a build folder raised one at every
//! restart. Each build asks once, until Reset Permissions ([`reset`])
//! clears macOS's entries and these notes together.
//!
//! Neither file decides anything about who is admitted: they only say what
//! to tell the person at the Mac, and whether to raise a dialog.

use serde::{Deserialize, Serialize};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const GRANTS: &str = "mac-grants.json";
const ASKED: &str = "mac-permissions-asked";
const ASKED_ACCESSIBILITY: &str = "mac-accessibility-asked";
/// The build that last held each grant, for telling a grant an update
/// voided from one never given.
const HELD: &str = "mac-grants-held.json";
/// How often a running host says what it holds, and how old a word may be
/// and still be that of a host that is running.
const EVERY: Duration = Duration::from_secs(3);
const STALE: Duration = Duration::from_secs(35);

/// What macOS lets the running host do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grants {
    pub screen: bool,
    pub accessibility: bool,
    /// The program the grants belong to, for the sentence saying which
    /// switch to turn on.
    pub program: String,
    /// Not held now, though an earlier build of the same program held it:
    /// System Settings may still show its switch on for that build, which
    /// macOS no longer counts (it ties a switch to a build's signature).
    #[serde(default)]
    pub screen_voided: bool,
    #[serde(default)]
    pub accessibility_voided: bool,
    /// When this was written, in seconds since 1970.
    pub at: u64,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// This program, as macOS would tell one build from the next: where it is,
/// how long it is and when it was written.
fn stamp() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let meta = std::fs::metadata(&exe).ok()?;
    Some(format!(
        "{}\n{}\n{}.{}\n",
        exe.display(),
        meta.size(),
        meta.mtime(),
        meta.mtime_nsec()
    ))
}

/// A permission macOS is asked for; the number is the shim's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Screen = 1,
    Accessibility = 2,
}

impl Ask {
    fn file(self) -> &'static str {
        match self {
            Ask::Screen => ASKED,
            Ask::Accessibility => ASKED_ACCESSIBILITY,
        }
    }
}

/// Whether this very program has already been asked for `which`, by a host
/// using `data_dir`.
pub fn asked_before(data_dir: &Path, which: Ask) -> bool {
    stamp()
        .is_some_and(|s| std::fs::read_to_string(data_dir.join(which.file())).is_ok_and(|a| a == s))
}

/// Notes that this program has now been asked for `which`.
pub fn note_asked(data_dir: &Path, which: Ask) {
    let Some(stamp) = stamp() else {
        return;
    };
    let path = data_dir.join(which.file());
    let temp = path.with_extension("new");
    let _ = std::fs::remove_file(&temp);
    if let Err(e) = pace_network::write_private(&temp, stamp.as_bytes())
        .and_then(|()| std::fs::rename(&temp, &path))
    {
        tracing::debug!("cannot note that macOS was asked for this program: {e}");
    }
}

/// Which build last held each grant, by its [`stamp`].
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    screen: Option<String>,
    accessibility: Option<String>,
}

/// Whether `kept` is another build of the program `stamp` is: the same
/// place, written again.
fn other_build(kept: Option<&str>, stamp: Option<&str>) -> bool {
    match (kept, stamp) {
        (Some(kept), Some(stamp)) => kept != stamp && kept.lines().next() == stamp.lines().next(),
        _ => false,
    }
}

fn read_now(data_dir: &Path) -> Grants {
    let (screen, accessibility) = (
        super::screen_recording_allowed(),
        super::accessibility_allowed(),
    );
    let stamp = stamp();
    let held_path = data_dir.join(HELD);
    let mut held: Held = std::fs::read(&held_path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let screen_voided = !screen && other_build(held.screen.as_deref(), stamp.as_deref());
    let accessibility_voided =
        !accessibility && other_build(held.accessibility.as_deref(), stamp.as_deref());
    let before = (held.screen.clone(), held.accessibility.clone());
    if screen {
        held.screen = stamp.clone();
    }
    if accessibility {
        held.accessibility = stamp.clone();
    }
    if (held.screen.clone(), held.accessibility.clone()) != before
        && let Ok(text) = serde_json::to_vec(&held)
    {
        let _ = pace_network::write_private(&held_path, &text);
    }
    Grants {
        screen,
        accessibility,
        program: std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        screen_voided,
        accessibility_voided,
        at: now(),
    }
}

fn write(path: &Path, grants: &Grants) {
    let Ok(text) = serde_json::to_vec(grants) else {
        return;
    };
    let temp = path.with_extension("json.new");
    let _ = std::fs::remove_file(&temp);
    if pace_network::write_private(&temp, &text)
        .and_then(|()| std::fs::rename(&temp, path))
        .is_err()
    {
        tracing::debug!("cannot write down this host's grants in {}", path.display());
    }
}

/// Keeps this host's word about its grants current, for as long as it
/// runs.
pub fn keep(data_dir: PathBuf) {
    let path = data_dir.join(GRANTS);
    let _ = std::thread::Builder::new()
        .name("mac-grants".into())
        .spawn(move || {
            loop {
                write(&path, &read_now(&data_dir));
                std::thread::sleep(EVERY);
            }
        });
}

/// What the host running from `data_dir` holds, if one is running.
pub fn of_running_host(data_dir: &Path) -> Option<Grants> {
    let text = std::fs::read(data_dir.join(GRANTS)).ok()?;
    let grants: Grants = serde_json::from_slice(&text).ok()?;
    (now().saturating_sub(grants.at) <= STALE.as_secs()).then_some(grants)
}

/// The bundles macOS lists Pace Remote under: the app, and the host's
/// helper app inside it. Reset Permissions touches these and nothing else.
const BUNDLES: [&str; 2] = ["com.paceremote.host", "com.paceremote.pace-remote"];
/// The privacy lists the host and the app are asked into.
const SERVICES: [&str; 4] = ["ScreenCapture", "Accessibility", "ListenEvent", "PostEvent"];

/// The bundles to clear: Pace Remote's own, or under the guard for real
/// data (`PACE_STANDIN_ONLY`) only test bundles that
/// `PACE_TEST_TCC_BUNDLES` names (`com.paceremote.test…`, comma between),
/// since the real ones' entries are the installed app's.
fn bundles() -> anyhow::Result<Vec<String>> {
    if !pace_network::standin::only() {
        return Ok(BUNDLES.iter().map(|b| (*b).to_owned()).collect());
    }
    let named: Vec<String> = std::env::var("PACE_TEST_TCC_BUNDLES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|b| b.starts_with("com.paceremote.test"))
        .map(str::to_owned)
        .collect();
    if named.is_empty() {
        anyhow::bail!(
            "on a stand-in machine Reset Permissions would clear the installed app's entries: \
             name test bundles in PACE_TEST_TCC_BUNDLES (com.paceremote.test…)"
        );
    }
    Ok(named)
}

/// Reset Permissions (`pace doctor reset-permissions`): clears Pace
/// Remote's own entries in macOS's privacy lists, switches an earlier
/// build left among them, which macOS ties to that build's signature and
/// no longer counts; forgets that this build asked, which would otherwise
/// keep it from asking again; and restarts the host's service, which then
/// asks afresh. `tccutil` needs no administrator for these.
pub fn reset(data_dir: &Path) -> anyhow::Result<()> {
    let bundles = bundles()?;
    let mut failed = Vec::new();
    for service in SERVICES {
        for bundle in &bundles {
            let out = std::process::Command::new("/usr/bin/tccutil")
                .args(["reset", service, bundle])
                .output();
            match out {
                Ok(out) if out.status.success() => {}
                // A bundle macOS has never seen is no failure: there was
                // nothing of it to clear.
                Ok(out) if String::from_utf8_lossy(&out.stderr).contains("No such bundle") => {}
                Ok(out) => failed.push(format!(
                    "{service} for {bundle}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )),
                Err(e) => anyhow::bail!("can't run tccutil: {e}"),
            }
        }
    }
    if !failed.is_empty() {
        anyhow::bail!("macOS didn't clear {}", failed.join("; "));
    }
    for note in [ASKED, ASKED_ACCESSIBILITY, HELD, GRANTS] {
        let _ = std::fs::remove_file(data_dir.join(note));
    }
    println!(
        "Cleared Pace Remote's entries in Screen Recording, Accessibility and Input \
         Monitoring, and forgot that this build asked."
    );
    // A program run from a build folder, outside the app, is listed by its
    // path, which no bundle names.
    if crate::macos::listed_as() != "Pace Remote" {
        println!(
            "This copy isn't inside the app, so macOS lists it by its path: remove its entries \
             in System Settings by hand (select it, then -)."
        );
    }
    if crate::service::restart(data_dir)? {
        println!(
            "Sharing started again: when macOS asks for Screen Recording and Accessibility, \
             allow both."
        );
    } else {
        println!(
            "Sharing isn't running as a service here: macOS asks the next time it starts \
             (pace share on)."
        );
    }
    Ok(())
}
