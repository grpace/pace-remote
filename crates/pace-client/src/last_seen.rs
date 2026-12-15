//! What each computer last said when it answered this device, and how old
//! that is: the Offline state of every app (brand/README.md, "States").
//!
//! A computer that stops answering keeps its card as it was, with the age
//! of what it shows. Kept beside the fleet's files, so it survives a
//! restart of the app and goes with the fleet when this device leaves.

use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

const FILE: &str = "last-seen.json";

/// How old a computer's time on disk may get before it is written again:
/// the lists are checked every few seconds, and an age is shown to the
/// minute.
const WRITE_EVERY: u64 = 60;

/// What a computer last said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct LastSeen {
    /// When it answered, in Unix seconds.
    pub at: u64,
    /// The way it was reached, where that labels something.
    pub way: String,
    /// The version it said it runs.
    pub version: Option<String>,
    /// Whether it said what it serves, and its SSH port when SSH was on.
    pub ssh_known: bool,
    /// Its SSH port, when it said SSH is on.
    pub ssh_port: Option<u16>,
}

#[derive(Default)]
struct Kept {
    seen: BTreeMap<String, LastSeen>,
    /// Each computer's time as the file holds it. Counted per computer: a
    /// phone's app is often gone within a minute, and one timer for the
    /// whole list would then have saved only the first to answer.
    on_disk: BTreeMap<String, u64>,
}

/// Per fleet folder: a process normally has one.
static KEPT: LazyLock<Mutex<HashMap<PathBuf, Kept>>> = LazyLock::new(Default::default);

fn with_kept<T>(dir: &Path, f: impl FnOnce(&mut Kept) -> T) -> T {
    let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let kept = all.entry(dir.to_owned()).or_insert_with(|| {
        let seen: BTreeMap<String, LastSeen> = fs::read(dir.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let on_disk = seen.iter().map(|(n, s)| (n.clone(), s.at)).collect();
        Kept { seen, on_disk }
    });
    f(kept)
}

/// Now, in Unix seconds.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `name` answered just now and said this.
pub fn note(dir: &Path, name: &str, mut seen: LastSeen) {
    // A peer's words: plain text, cut short.
    seen.version = seen
        .version
        .map(|v| pace_protocol::text::shown_within(&v, 64).into_owned());
    with_kept(dir, |kept| {
        let changed = kept.seen.get(name).is_none_or(|old| {
            (&old.way, &old.version, old.ssh_known, old.ssh_port)
                != (&seen.way, &seen.version, seen.ssh_known, seen.ssh_port)
        });
        let fresh = kept
            .on_disk
            .get(name)
            .is_some_and(|&at| seen.at.saturating_sub(at) < WRITE_EVERY);
        kept.seen.insert(name.to_owned(), seen);
        if !changed && fresh {
            return;
        }
        // Only a convenience: the next check writes it again.
        if let Ok(text) = serde_json::to_vec(&kept.seen) {
            let temp = dir.join(format!("{FILE}.{}", std::process::id()));
            if fs::write(&temp, text).is_ok() {
                if fs::rename(&temp, dir.join(FILE)).is_ok() {
                    kept.on_disk = kept.seen.iter().map(|(n, s)| (n.clone(), s.at)).collect();
                } else {
                    let _ = fs::remove_file(&temp);
                }
            }
        }
    });
}

/// What every computer last said, by its name.
pub fn all(dir: &Path) -> HashMap<String, LastSeen> {
    with_kept(dir, |kept| {
        kept.seen
            .iter()
            .map(|(n, s)| (n.clone(), s.clone()))
            .collect()
    })
}

/// How old something seen at `at` is, for the line on a computer's card:
/// "Seen 12 min ago", short enough for a phone's card beside its status.
/// The same words in every app.
#[uniffi::export]
pub fn last_seen_words(at: u64) -> String {
    let secs = now_secs().saturating_sub(at);
    let age = match secs {
        0..3_600 => format!("{} min", (secs / 60).max(1)),
        3_600..86_400 => format!("{} h", secs / 3_600),
        86_400..172_800 => "1 day".to_owned(),
        _ => format!("{} days", secs / 86_400),
    };
    format!("Seen {age} ago")
}

/// The banner over a fleet none of whose computers answers: what is out
/// of reach, what to do, and the button that checks again.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OfflineBanner {
    /// What is out of reach, in a few words.
    pub title: String,
    /// What to do.
    pub text: String,
    /// The button that checks again.
    pub action: String,
    /// The button's words while a check runs.
    pub busy_action: String,
}

/// The banner for `out_of_reach` of `total` computers. `None` while any of
/// them answers: then this device has its network, and each card says how
/// it stands.
#[uniffi::export]
pub fn offline_banner(out_of_reach: Vec<String>, total: u32) -> Option<OfflineBanner> {
    if total == 0 || out_of_reach.len() != total as usize {
        return None;
    }
    let (title, text) = match out_of_reach.as_slice() {
        [one] => (
            format!("Couldn't reach {one}"),
            "It isn't answering. Check that it's on and that this device has a network.".to_owned(),
        ),
        _ => (
            "Couldn't reach your computers".to_owned(),
            "None of them are answering. Check this device's network.".to_owned(),
        ),
    };
    Some(OfflineBanner {
        title,
        text,
        action: "Reconnect".to_owned(),
        busy_action: "Reconnecting…".to_owned(),
    })
}

/// What the empty list of computers says: what will be here, and how a
/// computer gets there.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct EmptyFleetWords {
    /// What will be here.
    pub title: String,
    /// How a computer gets here.
    pub text: String,
}

/// The empty list's words. `manages`: this device can add computers.
#[uniffi::export]
pub fn empty_fleet_words(manages: bool) -> EmptyFleetWords {
    let there = "Install Pace Remote on the computer, open it and choose Join a Fleet.";
    if manages {
        EmptyFleetWords {
            title: "Computers you add will be here".to_owned(),
            text: format!(
                "{there} Then, here, choose {}, then Enter Join Code, and type the code it shows.",
                crate::flows::words::ADD_A_DEVICE
            ),
        }
    } else {
        EmptyFleetWords {
            title: "Your computers will be here".to_owned(),
            text: format!("{there} An admin device adds it with the code it shows."),
        }
    }
}
