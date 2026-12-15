//! What a machine remembers about updates, in `update.json` in the host's
//! data directory: how the last update went.
//! None of it bears on trust: the keys are compiled in.

use crate::{BUILD_CHANNEL, Channel};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// What a machine remembers about updates between runs, kept in
/// `update.json` in its data folder.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Where to read the manifest instead of the built-in address. Hidden:
    /// for trying updates against a local server. Every check still
    /// applies to what it serves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_url: Option<String>,
    /// The last update tried here, and how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Record>,
    /// When the newest manifest read here was signed: one older is refused
    /// ([`crate::Freshness`]).
    #[serde(default)]
    pub newest_manifest: u64,
    /// Whether this computer checks for updates by itself, and what it
    /// does about one.
    #[serde(default)]
    pub auto: Auto,
    /// What the last check by itself found: a newer version, not yet
    /// installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<String>,
    /// When this computer last checked by itself, in Unix seconds.
    #[serde(default)]
    pub checked: u64,
    /// The host running on trial stopped as it was asked to, so the next
    /// start is not taken for a crash ([`Outcome::OnTrial`]).
    #[serde(default)]
    pub stopped_cleanly: bool,
}

/// What a computer does about updates by itself, set per computer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auto {
    /// Whether it checks, and whether it installs what it finds.
    pub mode: AutoMode,
    /// With [`AutoMode::Install`]: the hours it may install in, local
    /// time, as minutes after midnight, `(from, to)`. It may run past
    /// midnight. `None` is any time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<(u16, u16)>,
}

/// How much a computer does about updates by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AutoMode {
    /// Nothing is checked unless someone asks.
    #[default]
    Off,
    /// Checks, and says when a newer version exists.
    Notify,
    /// Checks, and installs inside the window.
    Install,
}

impl Auto {
    /// Whether `minute` (after local midnight) is inside the window.
    pub fn in_window(&self, minute: u16) -> bool {
        match self.window {
            None => true,
            Some((from, to)) if from <= to => (from..to).contains(&minute),
            Some((from, to)) => minute >= from || minute < to,
        }
    }

    /// In words, for `pace update --check`.
    pub fn describe(&self) -> String {
        let clock = |m: u16| format!("{:02}:{:02}", m / 60, m % 60);
        match (self.mode, self.window) {
            (AutoMode::Off, _) => "off: this computer checks only when asked".to_owned(),
            (AutoMode::Notify, _) => {
                "checks by itself and says when there is a newer version".to_owned()
            }
            (AutoMode::Install, None) => "checks by itself and installs at any time".to_owned(),
            (AutoMode::Install, Some((from, to))) => format!(
                "checks by itself and installs between {} and {}, this computer's time",
                clock(from),
                clock(to)
            ),
        }
    }
}

/// The last update: from which version to which, when, and how it ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The version it started on.
    pub from: String,
    /// The version it was to install.
    pub to: String,
    /// Seconds since the Unix epoch, when it started.
    pub at: u64,
    /// How it ended, or that it has not yet.
    pub outcome: Outcome,
}

/// How an update ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Outcome {
    /// Started and not finished: still running, or cut off.
    InProgress,
    /// Installed, and the service came back on the new version.
    Updated,
    /// The service came back on the new version, which is on trial until
    /// `until` (Unix seconds): if its host dies before then, the previous
    /// version is put back. Past that it is simply updated.
    OnTrial {
        /// When the trial ends, in Unix seconds.
        until: u64,
    },
    /// Installed; the host is not a service, so it runs the old version
    /// until someone restarts it.
    NeedsRestart,
    /// Installed, did not come up, and the previous version was put back.
    RolledBack {
        /// Why the new version did not come up.
        why: String,
    },
    /// This copy is on the new version; the system service runs a copy
    /// of its own, which could not be updated from here.
    ServiceBehind {
        /// Why the service's copy could not be updated.
        why: String,
    },
    /// Rolled back by hand (`pace update --rollback`).
    RolledBackByHand,
    /// Nothing changed.
    Failed {
        /// What went wrong.
        why: String,
    },
}

/// Where [`Settings`] is kept in a data folder.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("update.json")
}

/// Now, in seconds since the Unix epoch.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Settings {
    /// What is kept in `data_dir`, or the defaults when nothing is or it
    /// cannot be read.
    pub fn load(data_dir: &Path) -> Self {
        std::fs::read(path(data_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    /// Writes it to `data_dir`, making the folder if needed.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let file = path(data_dir);
        let tmp = file.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_vec_pretty(self).expect("settings always serialize"),
        )?;
        std::fs::rename(tmp, file)
    }

    /// The channel this machine follows: the one its build came from.
    pub fn channel(&self) -> Channel {
        default_channel()
    }

    /// Writes down `record` as the last update, keeping the rest.
    pub fn record(data_dir: &Path, record: Record) -> std::io::Result<()> {
        let mut settings = Self::load(data_dir);
        settings.last = Some(record);
        settings.save(data_dir)
    }
}

/// The channel a machine follows: the one its build came from, or stable
/// for a local build.
pub fn default_channel() -> Channel {
    BUILD_CHANNEL.parse().unwrap_or(Channel::Stable)
}

impl Record {
    /// One line for people.
    pub fn describe(&self) -> String {
        let when = ago(self.at);
        match &self.outcome {
            Outcome::InProgress => format!(
                "from {} to {}, started {when}, still in progress",
                self.from, self.to
            ),
            Outcome::Updated => format!("from {} to {} {when}: updated", self.from, self.to),
            Outcome::OnTrial { until } if now() >= *until => {
                format!("from {} to {} {when}: updated", self.from, self.to)
            }
            Outcome::OnTrial { until } => format!(
                "from {} to {} {when}: updated, and goes back to {} if its host stops within the \
                 next {}",
                self.from,
                self.to,
                self.from,
                pace_protocol::text::count(until.saturating_sub(now()).div_ceil(60), "minute")
            ),
            Outcome::NeedsRestart => format!(
                "from {} to {} {when}: installed, waiting for the host to be restarted",
                self.from, self.to
            ),
            Outcome::RolledBack { why } => format!(
                "from {} to {} {when}: rolled back to {} because {why}",
                self.from, self.to, self.from
            ),
            Outcome::ServiceBehind { why } => format!(
                "from {} to {} {when}: installed here, and the system service still runs its \
                 own older copy: {why}",
                self.from, self.to
            ),
            Outcome::RolledBackByHand => format!(
                "rolled back by hand from {} to {} {when}",
                self.to, self.from
            ),
            Outcome::Failed { why } => format!(
                "from {} to {} {when}: failed, nothing changed: {why}",
                self.from, self.to
            ),
        }
    }
}

/// "3 minutes ago", for a Unix time.
fn ago(unix: u64) -> String {
    let secs = now().saturating_sub(unix);
    match secs {
        0..120 => format!("{} ago", pace_protocol::text::count(secs, "second")),
        120..7200 => format!("{} minutes ago", secs / 60),
        7200..172_800 => format!("{} hours ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}
