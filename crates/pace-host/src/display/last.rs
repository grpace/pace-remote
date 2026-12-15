//! What the owner's devices last chose of this computer's screens: kept
//! with the computer, so the next session opens the same way from
//! whichever device connects. A guest's choices are its own and never
//! land here, and nor does a device used as a second screen.
//!
//! One small file in the host's data folder, `last-screen.json`. A file
//! that cannot be read or written costs only the memory of it.

use pace_protocol::monitor::{Join, Monitors, Offer, Restored, Shown};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

/// The last choice of what the picture shows, how a made screen joins the
/// desktop, and the privacy screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show: Option<Shown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join: Option<Join>,
    #[serde(default)]
    pub privacy: bool,
}

/// Where it is kept: in memory for the life of the host, which is its
/// only writer, and written to the file behind each change. A session
/// asks and changes it on the thread its connection runs on, which
/// waits for no disk.
#[derive(Debug, Clone)]
pub struct LastScreen {
    path: PathBuf,
    kept: Kept,
}

/// What each file held when the host first read it, and holds since.
static KEPT: Mutex<Vec<(PathBuf, Kept)>> = Mutex::new(Vec::new());

/// One file's choice, `None` while there is no file.
type Kept = Arc<Mutex<Option<Last>>>;

impl LastScreen {
    /// Reads the file, the first time this folder is asked for: call it
    /// where a read may wait.
    pub fn in_folder(data_dir: &Path) -> Self {
        let path = data_dir.join("last-screen.json");
        let mut all = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let kept = match all.iter().find(|(at, _)| *at == path) {
            Some((_, kept)) => kept.clone(),
            None => {
                let read = std::fs::read(&path)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
                let kept = Arc::new(Mutex::new(read));
                all.push((path.clone(), kept.clone()));
                kept
            }
        };
        Self { path, kept }
    }

    /// What was last chosen here, if anything.
    pub fn get(&self) -> Option<Last> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Changes what is remembered.
    pub fn change(&self, change: impl FnOnce(&mut Last)) {
        change(
            self.kept
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get_or_insert_default(),
        );
        let (path, kept) = (self.path.clone(), self.kept.clone());
        pace_network::elsewhere(move || {
            // One at a time, and each writes what is remembered when its
            // turn comes, so the last write is the last change.
            static WRITING: Mutex<()> = Mutex::new(());
            let _turn = WRITING.lock().unwrap_or_else(|e| e.into_inner());
            let last = kept
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
                .unwrap_or_default();
            let written = serde_json::to_vec_pretty(&last)
                .map_err(std::io::Error::other)
                .and_then(|json| std::fs::write(&path, json));
            if let Err(e) = written {
                tracing::warn!(
                    "cannot remember the last screen chosen, in {}: {e}",
                    path.display()
                );
            }
        });
    }
}

/// What to tell the device that opened the picture from what was
/// remembered: `wanted`, and why the host shows something else if it does.
pub fn restored(wanted: Shown, list: &Monitors) -> Restored {
    let why_not = (list.shown != wanted).then(|| match &wanted {
        Shown::Fitted => list
            .fitted
            .as_ref()
            .and_then(Offer::why_not)
            .unwrap_or("it cannot add a screen right now")
            .to_owned(),
        _ if list.chosen_on_host => "it shares the screen chosen in its own dialog".to_owned(),
        Shown::All => "it cannot show all its monitors as one picture now".to_owned(),
        Shown::Monitor(_) => "the monitor from last time isn't connected".to_owned(),
    });
    Restored { wanted, why_not }
}
