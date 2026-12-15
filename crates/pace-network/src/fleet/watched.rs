//! The fleet's folder as it was last read, for a decision that cannot
//! wait for a disk: who a host lets through its handshake.
//!
//! Reading the folder ([`FleetDir::load`]) is four files and a
//! signature check for each roster in them, and on a Windows service's
//! computer it may take a newer roster and write it. A host's handshakes
//! are judged on the thread its viewers' connections run on
//! (`QuicThread`), so a caller nobody knows, or a port scan, would hold
//! every viewer's picture up for as long as the reads took. [`Watched`]
//! reads on a thread of its own and hands a handshake what it read.
//!
//! What a handshake is given is never older than the folder by more
//! than a moment:
//!
//! - a roster this process writes (it adopts a newer one, joins a
//!   fleet, takes a statement of removal) is read again by the next
//!   decision, before it answers;
//! - one another program of this machine writes is seen within
//!   [`LOOK_EVERY`], by the files' sizes and times, and the folder is
//!   read whole every [`READ_EVERY`] whatever they say;
//! - if the watching thread has not looked for [`STALE`], the decision
//!   reads the folder itself, as it did before there was a thread.
//!
//! And the handshake is only the first of a host's checks: a caller it
//! lets through is judged again from the folder as it is then, before
//! anything is opened for it, and every few seconds while it stays.

use super::*;
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

/// How often the folder's files are looked at for a change.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How often the folder is read whole, changed or not.
pub const READ_EVERY: Duration = Duration::from_secs(5);
/// How long without a look before a decision reads the folder itself.
pub const STALE: Duration = Duration::from_secs(3);

/// Counts every change this process makes to a fleet's folder.
static WRITTEN: AtomicU64 = AtomicU64::new(0);

/// This process changed a fleet's folder: what [`Watched`] holds of it
/// is read again before it is next used.
pub(super) fn written() {
    WRITTEN.fetch_add(1, Ordering::Release);
}

/// Each file's size and time, the folder's own and, on a Windows
/// service's computer, the service's copy that [`FleetDir::load`]
/// follows.
type Look = Vec<Option<(u64, Option<SystemTime>)>>;

struct Read {
    /// The fleet, `None` outside one, or why the folder cannot be read.
    fleet: Result<Option<Fleet>, String>,
    /// [`WRITTEN`] before the read began.
    written: u64,
    look: Look,
    read: Instant,
}

/// A fleet's folder, read on a thread of its own. See the module.
pub struct Watched {
    dir: FleetDir,
    now: Mutex<Arc<Read>>,
    /// When the thread last looked, in milliseconds since `born`.
    looked: AtomicU64,
    born: Instant,
}

impl FleetDir {
    /// This folder, watched from now until the last holder lets go.
    pub fn watched(&self) -> Arc<Watched> {
        let watched = Arc::new(Watched {
            dir: self.clone(),
            now: Mutex::new(Arc::new(self.read_now())),
            looked: AtomicU64::new(0),
            born: Instant::now(),
        });
        let weak = Arc::downgrade(&watched);
        let started = std::thread::Builder::new()
            .name("pace-roster".into())
            .spawn(move || watch(weak));
        if let Err(e) = started {
            // Every decision then reads the folder itself, once the
            // first read is stale.
            tracing::warn!("cannot start the thread that watches the fleet's folder: {e}");
        }
        watched
    }

    fn look(&self) -> Look {
        #[cfg_attr(not(windows), expect(unused_mut))]
        let mut paths: Vec<PathBuf> = ["root.pub", "roster.json", "rivals.json", "removed.json"]
            .iter()
            .map(|name| self.path().join(name))
            .collect();
        #[cfg(windows)]
        if let Some(machine) = crate::machine::dir() {
            let pinned = machine
                .join(crate::machine::SERVICE)
                .join(crate::machine::PINNED);
            paths.push(pinned.join("roster.json"));
            paths.push(pinned.join("rivals.json"));
        }
        paths
            .iter()
            .map(|path| {
                fs::metadata(path)
                    .ok()
                    .map(|m| (m.len(), m.modified().ok()))
            })
            .collect()
    }

    fn read_now(&self) -> Read {
        // Both before the read: a change during it is then seen as one
        // made after it.
        let written = WRITTEN.load(Ordering::Acquire);
        let look = self.look();
        Read {
            fleet: self.load().map_err(|e| e.to_string()),
            written,
            look,
            read: Instant::now(),
        }
    }
}

fn watch(watched: Weak<Watched>) {
    loop {
        std::thread::sleep(LOOK_EVERY);
        let Some(watched) = watched.upgrade() else {
            return;
        };
        let held = watched.held();
        if held.written != WRITTEN.load(Ordering::Acquire)
            || held.read.elapsed() >= READ_EVERY
            || held.look != watched.dir.look()
        {
            watched.read_again(&held);
        }
        watched
            .looked
            .store(watched.born.elapsed().as_millis() as u64, Ordering::Release);
    }
}

impl Watched {
    fn held(&self) -> Arc<Read> {
        self.now.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn read_again(&self, before: &Read) -> Arc<Read> {
        let read = Arc::new(self.dir.read_now());
        // Said when it changes, not at every decision.
        match (&before.fleet, &read.fleet) {
            (Ok(_), Err(e)) => {
                tracing::warn!("cannot read the fleet roster, so refusing everyone: {e}")
            }
            (Err(_), Ok(_)) => tracing::info!("the fleet roster can be read again"),
            _ => {}
        }
        *self.now.lock().unwrap_or_else(|e| e.into_inner()) = read.clone();
        read
    }

    /// What the folder holds, read again first if this process changed
    /// it since, or if the thread that watches it has stopped looking.
    fn fresh(&self) -> Arc<Read> {
        let held = self.held();
        let looked = Duration::from_millis(self.looked.load(Ordering::Acquire));
        let unwatched =
            self.born.elapsed().saturating_sub(looked) >= STALE && held.read.elapsed() >= STALE;
        if held.written != WRITTEN.load(Ordering::Acquire) || unwatched {
            return self.read_again(&held);
        }
        held
    }

    /// Asks `question` of the fleet this device is in. `false` outside a
    /// fleet, and when the folder cannot be read: nobody is admitted on
    /// a roster that was not checked.
    pub fn decide(&self, question: impl FnOnce(&Fleet) -> bool) -> bool {
        match &self.fresh().fleet {
            Ok(Some(fleet)) => question(fleet),
            Ok(None) | Err(_) => false,
        }
    }
}
