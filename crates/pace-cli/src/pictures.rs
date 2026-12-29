//! The last pictures this device keeps of the computers it opens: where
//! they are, whether any are kept, and what deletes them. What may be
//! kept, and making the small picture, is the session's side
//! (`pace_client::pictures`); this half is here because the `pace` command
//! leaves a fleet and removes a computer too, and their pictures go then.
//!
//! One file a computer, `<its key>.jpg`, in `last-pictures/` beside the
//! fleet's folder, which only this user can read. Named by the key and not
//! by the name, so a rename keeps the picture and a machine that takes over
//! a name never shows the last one's.

use pace_network::{
    Fingerprint,
    fleet::{FleetDir, Standing},
};
use std::{fs, io, path::PathBuf, time::Duration};

/// The folder, beside the fleet's.
const FOLDER: &str = "last-pictures";
/// The switch, beside it: a file, so the app, a screen in a window of its
/// own and the next version read one answer, and leaving a fleet keeps it.
const SWITCH: &str = "last-pictures.json";
/// A picture being written, by any of this device's programs.
const HALF_WRITTEN: &str = "part";
/// How old one of those is before it is a leftover.
const LEFTOVER: Duration = Duration::from_secs(60);

#[derive(serde::Serialize, serde::Deserialize)]
struct Switch {
    keep: bool,
}

/// The pictures kept beside one fleet's folder.
#[derive(Debug, Clone)]
pub struct Pictures {
    beside: PathBuf,
}

impl Pictures {
    /// Those in `beside`, the folder the fleet's is in.
    pub fn beside(beside: impl Into<PathBuf>) -> Self {
        Self {
            beside: beside.into(),
        }
    }

    /// This device's own.
    pub fn of(paths: &crate::Paths) -> Self {
        Self::beside(paths.beside_fleet())
    }

    /// The folder they are in.
    pub fn folder(&self) -> PathBuf {
        self.beside.join(FOLDER)
    }

    /// Where the picture of the computer with this key is, kept or not.
    pub fn path(&self, key: &Fingerprint) -> PathBuf {
        self.folder().join(format!("{}.jpg", file_stem(key)))
    }

    /// Where it is written before it takes its place.
    pub fn half_written(&self, key: &Fingerprint) -> PathBuf {
        self.folder().join(format!(
            "{}.{}.{HALF_WRITTEN}",
            file_stem(key),
            std::process::id()
        ))
    }

    /// Whether pictures are kept: until the person says otherwise. A
    /// switch that is there and can't be read keeps none.
    pub fn on(&self) -> bool {
        match fs::read(self.beside.join(SWITCH)) {
            Ok(said) => serde_json::from_slice::<Switch>(&said).is_ok_and(|s| s.keep),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        }
    }

    /// Keeps pictures from now on, or keeps none and deletes those there
    /// are. The switch is written first: a picture on its way when they are
    /// deleted finds it off.
    pub fn set_on(&self, on: bool) -> io::Result<()> {
        fs::create_dir_all(&self.beside)?;
        let half = self.beside.join(format!("{SWITCH}.{}", std::process::id()));
        fs::write(&half, serde_json::to_vec(&Switch { keep: on })?)?;
        fs::rename(&half, self.beside.join(SWITCH))?;
        if on { Ok(()) } else { self.clear() }
    }

    /// Deletes every picture: on leaving the fleet, and with the switch.
    pub fn clear(&self) -> io::Result<()> {
        match fs::remove_dir_all(self.folder()) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    /// Whether a picture of the computer with this key may be there: they
    /// are kept, and the fleet's list has that computer.
    pub fn may_hold(&self, fleet: &FleetDir, key: &Fingerprint) -> bool {
        self.on() && listed(fleet).contains(key)
    }

    /// Deletes what should not be there: all of them once they are not
    /// kept, or this device (`own`, its keys) is in no fleet or was removed
    /// from it; and those of a computer the fleet's list no longer has.
    pub fn sweep(&self, fleet: &FleetDir, own: &[Fingerprint]) -> io::Result<()> {
        let there = match fs::read_dir(self.folder()) {
            Ok(there) => there,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        // A list that can't be read now says nothing of who is on it.
        let Ok(kept) = fleet.load() else {
            return if self.on() { Ok(()) } else { self.clear() };
        };
        let removed = matches!(fleet.standing(own), Ok(Some(Standing::Removed(_))));
        if !self.on() || kept.is_none() || removed {
            return self.clear();
        }
        let wanted: Vec<String> = listed(fleet).iter().map(file_stem).collect();
        for file in there.flatten() {
            let path = file.path();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            let keep = match path.extension().and_then(|e| e.to_str()) {
                Some("jpg") => wanted.iter().any(|w| w == stem),
                Some(HALF_WRITTEN) => file
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|at| at.elapsed().unwrap_or_default() < LEFTOVER),
                _ => false,
            };
            if !keep {
                match fs::remove_file(&path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

/// The keys of the computers the fleet's list has.
fn listed(fleet: &FleetDir) -> Vec<Fingerprint> {
    let Ok(Some(fleet)) = fleet.load() else {
        return Vec::new();
    };
    fleet
        .roster
        .members
        .iter()
        .filter_map(|m| m.host)
        .filter(|key| !fleet.roster.is_removed(key))
        .collect()
}

/// A key as a file's name: its digits, without `sha256:`, which Windows
/// takes for a stream of a file.
fn file_stem(key: &Fingerprint) -> String {
    let said = key.to_string();
    said.rsplit(':').next().unwrap_or_default().to_owned()
}

/// Sweeps after a change to the fleet the `pace` command or the app made.
pub(crate) fn sweep_after(paths: &crate::Paths) {
    let own: Vec<Fingerprint> = pace_network::Identity::fingerprint_at(&paths.viewer_key)
        .into_iter()
        .chain(paths.host_fingerprint().ok().flatten())
        .collect();
    if let Err(e) = Pictures::of(paths).sweep(&paths.fleet, &own) {
        tracing::warn!("couldn't delete a removed computer's last picture: {e}");
    }
}
