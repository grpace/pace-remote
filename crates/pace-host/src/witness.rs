//! Handing this host's audit entries to the fleet's other hosts as they
//! are written, and keeping theirs (`pace_network::witness` has the format
//! and the store).
//!
//! Every other host the roster lists with an address is a witness. This
//! host keeps a connection open to each one it can reach, with its host
//! key, and sends each new line of its audit log; a witness that was away
//! is brought up to date from the log when it answers again.

use crate::audit::{AuditLog, lines_after};
use pace_network::{
    Fingerprint, Identity, exchange,
    fleet::FleetDir,
    witness::{MAX_LINES, Store},
};
use pace_protocol::control::Purpose;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::watch;

/// The longest a witness has to take a batch of lines, over four.
const WAIT: Duration = Duration::from_millis(1000);
/// How long a witness that did not answer is left alone.
const RETRY: Duration = Duration::from_secs(20);
/// How often the roster is read for who the witnesses are.
const ROSTER_EVERY: Duration = Duration::from_secs(5);
/// How often an idle connection to a witness is used, so it stays open.
const KEEP_OPEN: Duration = Duration::from_secs(10);
/// Most bytes of lines in one message, well under a control message's
/// limit: one line alone may be longer and still goes.
const BATCH_BYTES: usize = 256 << 10;
/// Most witnesses a host sends to: the first in the roster's order.
const MOST: usize = 4;

/// What the writers of the log and the senders to the witnesses share.
pub struct Witnessing {
    /// The number of the newest line written.
    written: watch::Sender<u64>,
    /// The number of the newest line some witness holds.
    held: Mutex<u64>,
    held_news: watch::Sender<u64>,
    /// How many witnesses are connected now.
    connected: AtomicUsize,
}

impl Default for Witnessing {
    fn default() -> Self {
        Self {
            written: watch::channel(0).0,
            held: Mutex::new(0),
            held_news: watch::channel(0).0,
            connected: AtomicUsize::new(0),
        }
    }
}

impl Witnessing {
    /// The log wrote line `seq`.
    pub fn wrote(&self, seq: u64) {
        self.written.send_replace(seq);
    }

    fn holds(&self, seq: u64) {
        let mut held = self.held.lock().unwrap();
        if seq > *held {
            *held = seq;
            self.held_news.send_replace(seq);
        }
    }
}

/// The host's record: its audit log, the witnesses it is handed to, and
/// what this host keeps for the others.
pub struct Record {
    pub log: Arc<Mutex<AuditLog>>,
    pub witnessing: Arc<Witnessing>,
    /// What this host keeps of the other hosts' logs.
    pub store: Arc<Store>,
    data_dir: PathBuf,
    identity: Arc<Identity>,
}

impl Record {
    /// Opens the log, which signs every line it writes with this host's
    /// device key, and the store of what this host keeps for the others.
    pub fn open(data_dir: &Path, identity: Arc<Identity>) -> anyhow::Result<Self> {
        let witnessing = Arc::new(Witnessing::default());
        let mut log = AuditLog::open(data_dir, identity.clone())?;
        log.witnessed_by(witnessing.clone());
        Ok(Self {
            log: Arc::new(Mutex::new(log)),
            witnessing,
            store: Arc::new(Store::new(&pace_network::machine::service_dir(data_dir))),
            data_dir: data_dir.to_path_buf(),
            identity,
        })
    }

    /// Notes what a device of the fleet did here with its own key: opened
    /// the screen, logged in with SSH, used a kept shell. One entry,
    /// written before it happens and handed to the witnesses like any
    /// other, but never waited for and never a reason to refuse: a
    /// device's use is its owner's. An entry that cannot be written is
    /// said in the host's log.
    pub fn device(
        &self,
        fleet: &FleetDir,
        key: Fingerprint,
        node: &str,
        action: &str,
        detail: &str,
    ) {
        let name = fleet
            .load()
            .ok()
            .flatten()
            .and_then(|f| f.roster.member_with(&key).map(|m| m.name.clone()))
            .unwrap_or_else(|| key.to_string());
        let written = self.log.lock().unwrap().append(crate::audit::Entry {
            device: name,
            node: node.to_owned(),
            action: action.to_owned(),
            summary: detail.to_owned(),
            result: "ok".into(),
            key: Some(key.to_string()),
            ..Default::default()
        });
        if let Err(e) = written {
            tracing::error!("cannot write a device's {action} to the audit log: {e:#}");
        }
    }

    /// Notes something that happened here that is not one of the fleet's
    /// devices using its own key: what happened to a guest, by whoever
    /// did it (`crate::guests`). `device` is the name to write, as it is;
    /// `key` the key the entry is about, when it has one. Written like
    /// [`Record::device`]: before the fact, and never a reason to refuse.
    pub fn note(
        &self,
        device: &str,
        key: Option<Fingerprint>,
        node: &str,
        action: &str,
        detail: &str,
    ) {
        let written = self.log.lock().unwrap().append(crate::audit::Entry {
            device: device.to_owned(),
            node: node.to_owned(),
            action: action.to_owned(),
            summary: detail.to_owned(),
            result: "ok".into(),
            key: key.map(|key| key.to_string()),
            ..Default::default()
        });
        if let Err(e) = written {
            tracing::error!("cannot write {action} to the audit log: {e:#}");
        }
    }

    /// Starts handing the log to the fleet's other hosts, for as long as
    /// the host runs: the roster is read again every so often, so a host
    /// that joins becomes a witness and one that leaves stops being one.
    pub fn hand_to_witnesses(&self, fleet: FleetDir) {
        let (witnessing, path) = (self.witnessing.clone(), AuditLog::path(&self.data_dir));
        let log = self.log.clone();
        let identity = self.identity.clone();
        tokio::spawn(async move {
            let mut senders: HashMap<Fingerprint, (String, tokio::task::JoinHandle<()>)> =
                HashMap::new();
            loop {
                let wanted = witnesses(&fleet, identity.fingerprint());
                senders.retain(|key, (address, task)| {
                    let keep = wanted
                        .iter()
                        .any(|w| w.key == *key && w.address == *address);
                    if !keep {
                        task.abort();
                    }
                    keep
                });
                for witness in wanted {
                    if senders.contains_key(&witness.key) {
                        continue;
                    }
                    let task = tokio::spawn(keep_sending(
                        witnessing.clone(),
                        log.clone(),
                        path.clone(),
                        fleet.clone(),
                        identity.clone(),
                        witness.clone(),
                    ));
                    senders.insert(witness.key, (witness.address, task));
                }
                tokio::time::sleep(ROSTER_EVERY).await;
            }
        });
    }
}

/// Another host of the fleet, as the roster gives it.
#[derive(Debug, Clone)]
struct Witness {
    name: String,
    key: Fingerprint,
    address: String,
}

/// The fleet's other hosts that have an address: this host's witnesses.
fn witnesses(fleet: &FleetDir, own: Fingerprint) -> Vec<Witness> {
    let Ok(Some(fleet)) = fleet.load() else {
        return Vec::new();
    };
    if !fleet.roster.trusts_host(&own) {
        return Vec::new();
    }
    fleet
        .roster
        .members
        .iter()
        .filter_map(|m| {
            let key = m
                .host
                .filter(|k| *k != own && fleet.roster.trusts_host(k))?;
            Some(Witness {
                name: m.name.clone(),
                key,
                address: m.address.clone()?,
            })
        })
        .take(MOST)
        .collect()
}

/// Counts a witness as connected until dropped.
struct Connected<'a>(&'a Witnessing);

impl Drop for Connected<'_> {
    fn drop(&mut self) {
        self.0.connected.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn keep_sending(
    witnessing: Arc<Witnessing>,
    log: Arc<Mutex<AuditLog>>,
    path: PathBuf,
    fleet: FleetDir,
    identity: Arc<Identity>,
    witness: Witness,
) {
    let mut said = false;
    loop {
        let ended = send_to(&witnessing, &log, &path, &fleet, &identity, &witness).await;
        if let Err(e) = ended {
            // Once per stretch of silence: a host that is off is ordinary.
            if !std::mem::replace(&mut said, true) {
                tracing::info!(
                    "{} is not keeping this host's audit entries just now: {e:#}",
                    witness.name
                );
            }
        } else {
            said = false;
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// One connection to one witness, for as long as it lasts.
async fn send_to(
    witnessing: &Witnessing,
    log: &Mutex<AuditLog>,
    path: &Path,
    fleet: &FleetDir,
    identity: &Identity,
    witness: &Witness,
) -> anyhow::Result<()> {
    let address = with_port(&witness.address);
    // Among the tailnet's devices first: on the built-in Tailscale the
    // system's own lookup knows no tailnet names.
    let addr = pace_network::tailscale::resolve_host(&address)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{address} has no address"))?;
    let session = tokio::time::timeout(
        Duration::from_secs(6),
        pace_network::connect(
            addr,
            identity,
            pace_network::ServerTrust::Pinned(witness.key),
        ),
    )
    .await
    .map_err(|_| anyhow::anyhow!("no answer"))??;
    let conn = &session.conn;
    // Rosters are compared on the way, as on any connection: a host that
    // was off while the fleet changed learns of it here.
    tokio::time::timeout(
        Duration::from_secs(10),
        exchange::client(
            conn,
            fleet,
            identity.fingerprint(),
            witness.key,
            Purpose::Witness,
            None,
        ),
    )
    .await
    .map_err(|_| anyhow::anyhow!("the fleet exchange took too long"))??;
    let holds = pace_network::witness::send(conn, Vec::new()).await?;
    // A witness that holds more than this log has: the log went
    // backwards. Believed only as far as it can show a line this host
    // signed at that number.
    log.lock().unwrap().not_below(&holds);
    let mut held = holds.seq;
    tracing::info!(
        "{} keeps this host's audit entries (it holds up to entry {held})",
        witness.name
    );
    witnessing.connected.fetch_add(1, Ordering::SeqCst);
    let _connected = Connected(witnessing);
    let mut written = witnessing.written.subscribe();
    let (mut offset, own) = (0u64, identity.public());
    loop {
        // Marked before reading, so a line written meanwhile wakes the
        // wait below.
        written.borrow_and_update();
        let lines = lines_after(path, &own, held, &mut offset, MAX_LINES, BATCH_BYTES)?;
        let Some((last, _)) = lines.last() else {
            tokio::select! {
                changed = written.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                }
                why = conn.closed() => anyhow::bail!("the connection ended: {why}"),
                () = tokio::time::sleep(KEEP_OPEN) => {
                    pace_network::witness::send(conn, Vec::new()).await?;
                }
            }
            continue;
        };
        let last = *last;
        // A line a message cannot carry is left behind rather than sent
        // again and again: it would hold back every line after it, and
        // this host's record would stop there for as long as it ran.
        // Every field is capped when it is written, so this is the last
        // resort; the witnesses' copies show the gap it leaves.
        let mut sendable = Vec::with_capacity(lines.len());
        for (seq, line) in lines {
            if line.len() > pace_network::witness::MAX_LINE {
                tracing::error!(
                    seq,
                    bytes = line.len(),
                    "entry {seq} of this host's audit log is too long to hand to a witness (at \
                     most {} bytes); it stays in this host's log alone, and the other \
                     computers' copies will show the gap",
                    pace_network::witness::MAX_LINE
                );
                continue;
            }
            sendable.push(line);
        }
        let lines = sendable;
        let holds = tokio::time::timeout(WAIT * 4, pace_network::witness::send(conn, lines))
            .await
            .map_err(|_| anyhow::anyhow!("it stopped answering"))??;
        // A witness that holds more than this host ever wrote was told
        // another story once; what it took of this one is what counts.
        held = last;
        witnessing.holds(last.min(holds.seq));
    }
}

/// An address with the stream port when it names none.
fn with_port(address: &str) -> String {
    if address
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        address.to_owned()
    } else {
        format!("{address}:{}", pace_protocol::DEFAULT_PORT)
    }
}
