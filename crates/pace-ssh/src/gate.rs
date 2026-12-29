//! What the SSH server tells the host's audit log: each device's login,
//! and its use of a kept shell. The server holds no policy of its own
//! here; who may log in is the roster's word ([`crate::key::admit`]).

use pace_network::Fingerprint;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::sync::{Notify, watch};

/// The caller's tailnet node, as Tailscale named it.
#[derive(Debug, Clone, Default)]
pub struct Caller {
    /// For the audit log: its short name, or its address.
    pub label: String,
}

/// Where the host records what a device did over SSH.
pub trait Recorder: Send + Sync + 'static {
    /// Notes in the audit log what a device of the fleet did with its own
    /// key: `action` is `ssh_login`, or `kept_new`, `kept_attach` or
    /// `kept_end` with the kept shell's name as `detail`. An entry that
    /// cannot be written is said in the host's log.
    fn device(&self, key: Fingerprint, caller: &Caller, action: &str, detail: &str);
}

/// What a login is being used for, as the connected sign says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// A terminal: a shell, or a command run.
    Terminal,
    /// Files, over SFTP.
    Files,
}

/// One SSH login open now. A login that runs nothing at the moment (it has
/// opened nothing yet, or its device keeps the connection for the next
/// command) is on the list with neither set, and the sign does not show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenLogin {
    /// This process's number for it, for [`end_login`].
    pub id: u64,
    /// The device's key.
    pub key: String,
    /// It has a terminal open.
    pub terminal: bool,
    /// It has files open.
    pub files: bool,
}

/// The logins open in this process. A login can outlive the server that
/// took it (SSH moves to a new address and open sessions go on), so the
/// list belongs to the process.
fn list() -> &'static watch::Sender<Vec<OpenLogin>> {
    static LIST: OnceLock<watch::Sender<Vec<OpenLogin>>> = OnceLock::new();
    LIST.get_or_init(|| watch::Sender::new(Vec::new()))
}

/// What ends each login on the list.
static ENDERS: Mutex<Option<HashMap<u64, Arc<Notify>>>> = Mutex::new(None);

/// The logins open now, and each change to them.
pub fn watch_logins() -> watch::Receiver<Vec<OpenLogin>> {
    list().subscribe()
}

/// Ends one login, telling its device why ([`crate::DISCONNECTED_HERE`]).
/// False when it has already gone.
pub fn end_login(id: u64) -> bool {
    let enders = ENDERS.lock().unwrap_or_else(|e| e.into_inner());
    match enders.as_ref().and_then(|enders| enders.get(&id)) {
        Some(ender) => {
            // A stored wake: the login's task may be busy for a moment.
            ender.notify_one();
            true
        }
        None => false,
    }
}

/// A login's line on the list, for as long as the login lasts.
pub(crate) struct Open {
    id: u64,
    running: Running,
}

/// How many terminals and how many file sessions a login runs now. Changed
/// only under the list's lock.
type Running = Arc<Mutex<[usize; 2]>>;

impl Open {
    pub(crate) fn new(key: Fingerprint, ender: Arc<Notify>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        ENDERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(id, ender);
        list().send_modify(|open| {
            open.push(OpenLogin {
                id,
                key: key.to_string(),
                terminal: false,
                files: false,
            });
        });
        Self {
            id,
            running: Arc::default(),
        }
    }

    /// What the login's channels say they are used with.
    pub(crate) fn uses(&self) -> Uses {
        Uses {
            id: self.id,
            running: self.running.clone(),
        }
    }
}

/// Puts what a login's channels run on its line.
#[derive(Clone)]
pub(crate) struct Uses {
    id: u64,
    running: Running,
}

impl Uses {
    /// The login is used for `what` until the returned guard is dropped.
    pub(crate) fn using(&self, what: Use) -> InUse {
        self.count(what, |n| n + 1);
        InUse {
            uses: self.clone(),
            what,
        }
    }

    fn count(&self, what: Use, change: impl FnOnce(usize) -> usize) {
        list().send_if_modified(|open| {
            let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
            let n = &mut running[what as usize];
            *n = change(*n);
            let now = *n > 0;
            let Some(login) = open.iter_mut().find(|login| login.id == self.id) else {
                return false;
            };
            let flag = match what {
                Use::Terminal => &mut login.terminal,
                Use::Files => &mut login.files,
            };
            std::mem::replace(flag, now) != now
        });
    }
}

/// One thing a login runs, for as long as it runs.
pub(crate) struct InUse {
    uses: Uses,
    what: Use,
}

impl Drop for InUse {
    fn drop(&mut self) {
        self.uses.count(self.what, |n| n.saturating_sub(1));
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        if let Some(enders) = ENDERS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            enders.remove(&self.id);
        }
        list().send_modify(|open| open.retain(|login| login.id != self.id));
    }
}
