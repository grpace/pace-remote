//! A host's audit entries, and one host keeping another's.
//!
//! A host's audit log (which devices opened it, and how) is a file on
//! that host, so anything running as its user can
//! rewrite it. To outlive that, each entry is handed to the fleet's other
//! hosts as it is written: a **witness** keeps the lines another host
//! sends it, in the order they came, and never changes or drops one.
//!
//! This module holds the entry's format ([`Entry`], [`hash_of`]), shared
//! by the host that writes it, the witness that keeps it and the device
//! that reads both, and the witness's store ([`Store`]). The messages are
//! `Control::Witness` and `Control::Witnessed`, on the stream after a
//! fleet exchange whose purpose is `witness`.

use crate::{DevicePublic, Fingerprint, Identity, NetError, recv_control, send_control};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use pace_protocol::control::{AuditLine, Control, MAX_AUDIT_TEXT};
use quinn::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The audit log's file in a host's data folder (its `service` folder on
/// a computer whose host is a system service).
pub const LOG: &str = "audit.jsonl";

/// The folder of a host's data where it keeps the other hosts' entries
/// ([`Store`]).
pub const STORE: &str = "witness";

/// The hash a first entry names as the one before it.
pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

/// Most lines one `Witness` message carries.
pub const MAX_LINES: usize = 64;

/// Most bytes of an entry's `summary` or `result` the log keeps. Past
/// that, [`capped`] keeps the start and names the full length and the
/// SHA-256, so the entry can still be matched against what was asked.
pub const MAX_SUMMARY: usize = 64 << 10;

/// Most bytes of an entry's other text.
pub const MAX_FIELD: usize = 1 << 10;

/// Most bytes of one line of a log. Every field is capped before an entry
/// is written ([`Entry::capped`]), so a line is far smaller than this; a
/// line past it is never handed to a witness, since a message that cannot
/// be read would otherwise be sent again and again and no line after it
/// would ever go ([`pace_protocol::control::MAX_MESSAGE`]).
pub const MAX_LINE: usize = 256 << 10;

/// `text`, kept whole up to `max` bytes; beyond that its start, its full
/// length and its SHA-256, so a long command line or path is still
/// matched against the exact one. Cut on a character boundary.
pub fn capped(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    format!(
        "{}… [{} bytes in all, sha256 {}]",
        &text[..cut],
        text.len(),
        hex::encode(Sha256::digest(text.as_bytes()))
    )
}

/// What a device of the fleet does that a host logs. The host writes only
/// these, and every place that shows the log has words for each
/// (`pace_cli::activity::said`).
pub mod device_action {
    /// A viewing session opened.
    pub const VIEW: &str = "view";
    /// A viewing session that ended another device's; `summary` is that
    /// device's name.
    pub const TAKE_OVER: &str = "take_over";
    /// An SSH login, once per connection.
    pub const SSH_LOGIN: &str = "ssh_login";
    /// A kept shell started, attached to or ended; `summary` is its name.
    pub const KEPT_NEW: &str = "kept_new";
    /// A device attached to a kept shell; `summary` is its name.
    pub const KEPT_ATTACH: &str = "kept_attach";
    /// A kept shell ended; `summary` is its name.
    pub const KEPT_END: &str = "kept_end";
    /// A kept shell renamed; `summary` is its new name.
    pub const KEPT_RENAME: &str = "kept_rename";
}

/// One entry, without its own hash. Field order is the hashed order; the
/// fields after `prev` are left out when empty, so entries written before
/// they existed hash as they always did.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub seq: u64,
    /// UTC, such as `2026-11-18T14:03:09Z`.
    pub time: String,
    /// The device that acted, by its name in the roster, or its key when
    /// the roster does not list it.
    pub device: String,
    /// The caller's tailnet node, or its address when Tailscale could not
    /// name it.
    pub node: String,
    pub action: String,
    /// What was asked, without contents: a command line, a path and a
    /// length, a key name. Empty in an `after` entry: its `before` has it.
    pub summary: String,
    /// `starting`, `ok...`, `refused: <why>` or `failed: <why>`.
    pub result: String,
    pub prev: String,
    /// The key the caller proved in the TLS handshake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// `before` (about to run) or `after` (how it ended). Absent for a
    /// refusal, which is the whole story in one entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    /// In an `after` entry, the `seq` of its `before`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
}

impl Entry {
    /// The entry with every text field capped, as it is written: nothing
    /// a caller supplies can make a line too long to hand to a witness.
    /// Without it one entry with a long enough field could write a line
    /// no message could carry — and
    /// the host then handed its witnesses that line, and only that line,
    /// for as long as it ran.
    #[must_use]
    pub fn capped(mut self) -> Self {
        self.summary = capped(&self.summary, MAX_SUMMARY);
        self.result = capped(&self.result, MAX_SUMMARY);
        for field in [&mut self.device, &mut self.node, &mut self.action] {
            *field = capped(field, MAX_FIELD);
        }
        for text in [&mut self.key, &mut self.step].into_iter().flatten() {
            *text = capped(text, MAX_FIELD);
        }
        self
    }
}

/// Prefixed to a line's hash before the host that wrote it signs it, so
/// the signature can pass for nothing else that device key signs.
pub const LINE_CONTEXT: &[u8] = b"paceremote audit line v1\0";

/// An entry as a line of the log: its fields, its hash, and the signature
/// of the host whose log it is over that hash.
///
/// The signature is what makes a copy kept elsewhere evidence. A witness
/// keeps lines in a file of its own, and an admin device
/// is shown the copy rather than the host's own log, so without it any
/// host of the fleet could write whatever it liked into another host's
/// record — inventing actions, or displacing the real ones — and the
/// honest host would be the one shown as having changed its log.
#[derive(Clone, Serialize, Deserialize)]
pub struct Line {
    #[serde(flatten)]
    pub entry: Entry,
    pub hash: String,
    /// Base64 of the host's device-key signature (ECDSA P-256 with
    /// SHA-256) over [`LINE_CONTEXT`] and the hex of `hash`. Absent only
    /// in a log written before lines were signed; a witness refuses such
    /// a line and a reader does not count it as evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

/// An entry's hash: the SHA-256 of its fields as compact JSON, in hex.
pub fn hash_of(entry: &Entry) -> String {
    let body = serde_json::to_string(entry).expect("an entry always serializes");
    hex::encode(Sha256::digest(body.as_bytes()))
}

/// What a host signs for one line: the entry's number and its hash. The
/// number is in it so that a copy cannot be moved: a witness holding one
/// of a host's lines cannot offer it as another entry of that host's log.
fn signed_body(seq: u64, hash: &str) -> Vec<u8> {
    let mut body = seq.to_le_bytes().to_vec();
    body.extend_from_slice(hash.as_bytes());
    body
}

/// The signature a host puts on a line of its log: over the entry's
/// number and hash, with the key the roster gives that host.
pub fn sign_line(
    identity: &Identity,
    seq: u64,
    hash: &str,
) -> Result<String, crate::IdentityError> {
    Ok(B64.encode(identity.sign(LINE_CONTEXT, &signed_body(seq, hash))?))
}

/// Whether `line` carries the signature of `key` over its own number and
/// hash: the host the line is about wrote it, at that number, and nothing
/// since has changed a field.
pub fn signed_by(line: &Line, key: &DevicePublic) -> bool {
    let Some(signature) = line.signature.as_deref().and_then(|s| B64.decode(s).ok()) else {
        return false;
    };
    hash_of(&line.entry) == line.hash
        && key.verify(
            LINE_CONTEXT,
            &signed_body(line.entry.seq, &line.hash),
            &signature,
        )
}

/// Reads a line of a log, if it is an entry whose hash is its own. Says
/// nothing about the signature: [`signed_by`] does, where the key of the
/// host it is about is known.
pub fn parse(line: &str) -> Option<Line> {
    let parsed: Line = serde_json::from_str(line).ok()?;
    (hash_of(&parsed.entry) == parsed.hash).then_some(parsed)
}

/// An entry as a reader is sent it: its texts cut to
/// [`MAX_AUDIT_TEXT`] characters, with its hash and the signature of the
/// host whose log it is (the hash covers the whole entry, so the cut
/// texts are checked by comparing them with the copy beside them, and
/// the signature says which host wrote the entry they came from).
pub fn to_reader(line: Line) -> AuditLine {
    let cut = |t: &str| match t.char_indices().nth(MAX_AUDIT_TEXT) {
        Some((at, _)) => format!("{}…", &t[..at]),
        None => t.to_owned(),
    };
    let (signature, e) = (line.signature, line.entry);
    AuditLine {
        seq: e.seq,
        time: e.time,
        device: e.device,
        node: e.node,
        action: e.action,
        summary: cut(&e.summary),
        result: cut(&e.result),
        step: e.step,
        of: e.of,
        prev: e.prev,
        key: e.key,
        hash: Some(line.hash),
        signature,
        received: None,
    }
}

/// An entry as a reader was sent it, back in the shape the host hashed
/// and signed. Where a text was cut on the way ([`MAX_AUDIT_TEXT`]) this
/// is not what was signed, which is why [`reader_proven`] compares the
/// hash rather than trusting the words.
pub fn from_reader(line: &AuditLine) -> Entry {
    Entry {
        seq: line.seq,
        time: line.time.clone(),
        device: line.device.clone(),
        node: line.node.clone(),
        action: line.action.clone(),
        summary: line.summary.clone(),
        result: line.result.clone(),
        prev: line.prev.clone(),
        key: line.key.clone(),
        step: line.step.clone(),
        of: line.of,
    }
}

/// Whether `key` signed an entry at this line's number with this line's
/// hash: the entry is one the host it is about really wrote, and at that
/// number. A witness that invents an entry, renumbers one, or alters the
/// hash cannot produce this; what it can still do is render the words of
/// a real entry differently, which [`reader_proven`] catches wherever the
/// words were not cut on the way.
pub fn reader_signed(line: &AuditLine, key: &DevicePublic) -> bool {
    let (Some(hash), Some(signature)) = (
        line.hash.as_deref(),
        line.signature.as_deref().and_then(|s| B64.decode(s).ok()),
    ) else {
        return false;
    };
    key.verify(LINE_CONTEXT, &signed_body(line.seq, hash), &signature)
}

/// Whether `key` signed exactly the words shown: the fields hash to the
/// hash the signature covers, so nothing was cut on the way and nothing
/// has been changed since. A line whose `summary` or `result` was cut to
/// [`MAX_AUDIT_TEXT`] characters is [`reader_signed`] but not this.
pub fn reader_proven(line: &AuditLine, key: &DevicePublic) -> bool {
    line.hash.as_deref() == Some(hash_of(&from_reader(line)).as_str()) && reader_signed(line, key)
}

/// One line of a witness's file: a line of another host's log exactly as
/// that host sent it, and what the witness saw of its arrival.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    /// When it arrived, seconds since the Unix epoch, by this clock.
    received: u64,
    /// What did not fit when it arrived: it did not follow the entry held
    /// before it, or it claims the number of an entry already held.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    /// It claims the number of an entry already held, with other
    /// contents: kept as what the sender said later, never as the entry.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    again: bool,
    line: String,
}

/// What a witness holds of one host: its newest entry, and that line as
/// it came, which the witness hands back as proof that it holds it.
#[derive(Debug, Clone, Default)]
struct Head {
    seq: u64,
    hash: String,
    line: Option<String>,
}

/// A witness's store: one file per host it keeps entries for, in
/// `witness/` of its data folder, named by that host's key, with that
/// host's public key beside it in a `.pub` file (the key every line in
/// the file was checked against, and the one a reader is given so it can
/// check them itself). Lines are only ever added.
pub struct Store {
    dir: PathBuf,
    heads: Mutex<HashMap<Fingerprint, Head>>,
}

impl Store {
    /// The copies this host keeps of other hosts' logs, in `data_dir`.
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join(STORE),
            heads: Mutex::default(),
        }
    }

    fn path(&self, source: &Fingerprint) -> PathBuf {
        self.dir
            .join(format!("{}.jsonl", hex::encode(source.as_bytes())))
    }

    fn key_path(&self, source: &Fingerprint) -> PathBuf {
        self.dir
            .join(format!("{}.pub", hex::encode(source.as_bytes())))
    }

    /// The public key of the host whose log this is, as the witness wrote
    /// it down from the connection that handed over the lines. Its
    /// fingerprint is the file's name, so a reader checks it against the
    /// roster and then checks every line against the key itself.
    pub fn signer(&self, source: &Fingerprint) -> Option<DevicePublic> {
        let text = fs::read_to_string(self.key_path(source)).ok()?;
        DevicePublic::from_base64(&text).filter(|k| k.fingerprint() == *source)
    }

    fn records(&self, source: &Fingerprint) -> std::io::Result<Vec<Record>> {
        let file = match fs::File::open(self.path(source)) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut records = Vec::new();
        for line in std::io::BufReader::new(file).lines() {
            if let Ok(record) = serde_json::from_str::<Record>(&line?) {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// The newest entry held for `source`, read from the file once.
    fn head(&self, source: &Fingerprint) -> std::io::Result<Head> {
        if let Some(head) = self.heads.lock().unwrap().get(source) {
            return Ok(head.clone());
        }
        let mut head = Head::default();
        for record in self.records(source)? {
            if !record.again
                && let Some(line) = parse(&record.line)
                && line.entry.seq > head.seq
            {
                head = Head {
                    seq: line.entry.seq,
                    hash: line.hash,
                    line: Some(record.line),
                };
            }
        }
        self.heads.lock().unwrap().insert(*source, head.clone());
        Ok(head)
    }

    /// Takes lines the host whose key is `signer` sent, in order, and has
    /// them on disk before returning the number of its newest entry held
    /// now. The rule:
    ///
    /// - A line that is not an entry whose hash is its own, or that
    ///   `signer` did not sign, is refused, with every line after it. A
    ///   witness keeps only what the host it is keeping for signed, so a
    ///   copy is evidence of what that host wrote and of nothing else.
    /// - An entry numbered above the newest held is kept. When it does
    ///   not follow that one (its number skips, or its `prev` is not the
    ///   held entry's hash), it is kept with that said beside it.
    /// - An entry numbered at or below the newest held is the sender going
    ///   back: kept beside the first, with that said, unless it is the
    ///   same line again. What was held first is never replaced.
    pub fn take(&self, signer: &DevicePublic, lines: &[String], now: u64) -> Result<u64, String> {
        let io = |e: std::io::Error| format!("the witness can't write its record: {e}");
        let source = &signer.fingerprint();
        let mut head = self.head(source).map_err(io)?;
        if lines.is_empty() {
            return Ok(head.seq);
        }
        let mut earlier: Option<Vec<Record>> = None;
        let mut out = String::new();
        for text in lines.iter().take(MAX_LINES) {
            if text.len() > MAX_LINE {
                return Err(format!(
                    "a line is {} bytes, past the {MAX_LINE} a line of a log may be",
                    text.len()
                ));
            }
            let Some(line) = parse(text) else {
                return Err("a line isn't an audit entry, or its hash isn't its own".into());
            };
            if !signed_by(&line, signer) {
                return Err(format!(
                    "entry {} doesn't carry the signature of the computer whose log it is: a \
                     witness keeps only what that computer signed",
                    line.entry.seq
                ));
            }
            let seq = line.entry.seq;
            let again = seq <= head.seq;
            let problem = if !again {
                let follows = seq == head.seq + 1 && line.entry.prev == head.hash;
                let first = head.seq == 0;
                let problem = (!follows && !first).then(|| {
                    if seq == head.seq + 1 {
                        format!(
                            "entry {seq} doesn't follow entry {} as it is held here: the log \
                             before it was rewritten",
                            head.seq
                        )
                    } else if seq == head.seq + 2 {
                        format!("entry {} never came here", head.seq + 1)
                    } else {
                        format!("entries {} to {} never came here", head.seq + 1, seq - 1)
                    }
                });
                head = Head {
                    seq,
                    hash: line.hash,
                    line: Some(text.clone()),
                };
                problem
            } else {
                if earlier.is_none() {
                    earlier = Some(self.records(source).map_err(io)?);
                }
                let again = earlier
                    .as_ref()
                    .is_some_and(|all| all.iter().any(|r| r.line == *text));
                if again {
                    continue;
                }
                Some(format!(
                    "entry {seq} was sent again with other contents than the entry {seq} held \
                     here"
                ))
            };
            let record = Record {
                received: now,
                problem,
                again,
                line: text.clone(),
            };
            out.push_str(&serde_json::to_string(&record).expect("a record serializes"));
            out.push('\n');
        }
        if !out.is_empty() {
            fs::create_dir_all(&self.dir).map_err(io)?;
            let path = self.path(source);
            if !path.exists() {
                crate::write_private(&path, b"").map_err(io)?;
            }
            // The key every line in this file was checked against, for
            // the device that reads the copy back.
            let key_path = self.key_path(source);
            if !key_path.exists() {
                crate::write_private(&key_path, signer.to_base64().as_bytes()).map_err(io)?;
            }
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .map_err(io)?;
            file.write_all(out.as_bytes())
                .and_then(|()| file.sync_data())
                .map_err(io)?;
        }
        self.heads.lock().unwrap().insert(*source, head.clone());
        Ok(head.seq)
    }

    /// The newest entry held for `source`, and that line as it came: what
    /// a witness answers with, so the host can check its own signature on
    /// it and know the number is one it really wrote.
    pub fn newest(&self, source: &Fingerprint) -> (u64, Option<String>) {
        match self.head(source) {
            Ok(head) => (head.seq, head.line),
            Err(_) => (0, None),
        }
    }

    /// What is held for `source`, as a reader is sent it: the newest
    /// `limit` entries before `before`, oldest first, each as it first
    /// arrived; how many are held; and what did not fit, in words.
    pub fn read(
        &self,
        source: &Fingerprint,
        before: Option<u64>,
        limit: usize,
    ) -> std::io::Result<crate::audit::Entries> {
        let mut kept = VecDeque::with_capacity(limit);
        let (mut total, mut problems) = (0u64, Vec::new());
        for record in self.records(source)? {
            let Some(line) = parse(&record.line) else {
                continue;
            };
            problems.extend(record.problem.clone());
            // A second claim to a number already held is evidence, not
            // the entry.
            if record.again {
                continue;
            }
            total += 1;
            if before.is_some_and(|b| line.entry.seq >= b) || limit == 0 {
                continue;
            }
            if kept.len() == limit {
                kept.pop_front();
            }
            let mut entry = to_reader(line);
            entry.received = Some(record.received);
            kept.push_back(entry);
        }
        Ok(crate::audit::Entries {
            entries: kept.into(),
            total,
            intact: problems.is_empty(),
            problems,
            signer: self.signer(source).map(|k| k.to_base64()),
            earlier: Vec::new(),
        })
    }
}

/// What a witness says it holds of this host's log: the number of its
/// newest entry, and that entry's line, which the host checks its own
/// signature on before it believes the number ([`Holds::proved`]).
#[derive(Debug, Clone, Default)]
pub struct Holds {
    pub seq: u64,
    pub line: Option<String>,
}

impl Holds {
    /// The number, if `line` is a line this host signed at that number:
    /// a witness that says it holds more than it was given cannot show
    /// one, since the signature is this host's own. `None` when there is
    /// no proof, which leaves the host's own numbering alone.
    pub fn proved(&self, own: &DevicePublic) -> Option<u64> {
        if self.seq == 0 {
            return Some(0);
        }
        let line = parse(self.line.as_deref()?)?;
        (line.entry.seq == self.seq && signed_by(&line, own)).then_some(self.seq)
    }
}

/// The sender's side: hands `lines` of its own log to the witness on
/// `conn`, on a stream of their own, and returns what the witness says it
/// holds now. With no lines, only asks.
pub async fn send(conn: &Connection, lines: Vec<String>) -> Result<Holds, NetError> {
    let (mut send, mut recv) = conn.open_bi().await?;
    send_control(&mut send, &Control::Witness { lines }).await?;
    let _ = send.finish();
    match recv_control(&mut recv).await? {
        Some(Control::Witnessed { seq, line }) => Ok(Holds { seq, line }),
        Some(Control::Bye { reason }) => Err(NetError::Refused(reason)),
        Some(other) => Err(NetError::Control(format!(
            "unexpected answer from a witness: {other:?}"
        ))),
        None => Err(NetError::Control(
            "the witness closed the stream without answering".into(),
        )),
    }
}

/// How often a witness looks again at whether it may still keep for the
/// host on a connection ([`serve`]).
pub const RECHECK: std::time::Duration = std::time::Duration::from_secs(5);

/// The witness's side: answers the messages of the host whose key is
/// `signer` on `conn` until it closes, keeping what it sends in `store`.
/// Only lines that host signed are kept, so what the witness holds is
/// evidence of what that host wrote and of nothing else.
///
/// `still` says whether the two are still hosts of one fleet, or why
/// not: it is asked every [`RECHECK`] for as long as the connection is
/// open, which may be days, and a connection whose host, or whose
/// witness, the fleet has taken out is closed with the reason. Without
/// it the connection outlived the removal of either end for good.
pub async fn serve(
    conn: &Connection,
    store: &Store,
    signer: &DevicePublic,
    still: impl Fn() -> Result<(), String>,
) {
    let source = signer.fingerprint();
    let mut recheck = tokio::time::interval(RECHECK);
    loop {
        let (mut send, mut recv) = tokio::select! {
            stream = conn.accept_bi() => match stream {
                Ok(stream) => stream,
                Err(_) => break,
            },
            _ = recheck.tick() => {
                if let Err(why) = still() {
                    tracing::warn!(%source, "no longer keeping a host's audit entries: {why}");
                    conn.close(6u32.into(), why.as_bytes());
                    break;
                }
                continue;
            }
        };
        let answer = match recv_control(&mut recv).await {
            Ok(Some(Control::Witness { lines })) => {
                let now = pace_protocol::now_micros() / 1_000_000;
                match store.take(signer, &lines, now) {
                    Ok(_) => {
                        let (seq, line) = store.newest(&source);
                        Control::Witnessed { seq, line }
                    }
                    Err(reason) => {
                        tracing::warn!(%source, "refused lines of a host's audit log: {reason}");
                        Control::Bye { reason }
                    }
                }
            }
            _ => Control::Bye {
                reason: "expected lines of an audit log".into(),
            },
        };
        if send_control(&mut send, &answer).await.is_err() {
            break;
        }
        let _ = send.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A log of `n` entries, each following the one before, each signed
    /// by the host it belongs to.
    fn log(host: &Identity, n: u64, what: &str) -> Vec<String> {
        let mut prev = GENESIS.to_owned();
        (1..=n)
            .map(|seq| {
                let entry = Entry {
                    seq,
                    time: "2026-11-19T10:00:00Z".into(),
                    device: "buildbox".into(),
                    action: "screenshot".into(),
                    summary: format!("{what} {seq}"),
                    result: "starting".into(),
                    prev: prev.clone(),
                    ..Entry::default()
                };
                let hash = hash_of(&entry);
                prev = hash.clone();
                let signature = Some(sign_line(host, seq, &hash).unwrap());
                serde_json::to_string(&Line {
                    entry,
                    hash,
                    signature,
                })
                .unwrap()
            })
            .collect()
    }

    /// What a witness keeps cannot be rewritten by the host it is for.
    #[test]
    fn a_witness_keeps_what_came_first() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path());
        let (one, two, three) = (
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
            Identity::generate().unwrap(),
        );
        let (key1, key2, key3) = (one.public(), two.public(), three.public());
        let honest = log(&one, 4, "make");
        assert_eq!(store.take(&key1, &[], 10), Ok(0));
        assert_eq!(store.take(&key1, &honest[..3], 10), Ok(3));
        // The same lines again change nothing.
        assert_eq!(store.take(&key1, &honest[..3], 11), Ok(3));
        let read = store.read(&key1.fingerprint(), None, 10).unwrap();
        assert_eq!((read.total, read.intact), (3, true));
        assert_eq!(read.entries[2].summary, "make 3");
        assert_eq!(read.entries[2].received, Some(10));
        // The key every line was checked against is kept beside them, for
        // the device that reads the copy back.
        assert_eq!(read.signer.as_deref(), Some(key1.to_base64()).as_deref());

        // The host rewrites its log and sends the new story: entries 2
        // and 3 with other contents, and a 4 that follows them.
        let rewritten = log(&one, 4, "rm");
        assert_eq!(store.take(&key1, &rewritten[1..], 20), Ok(4));
        let read = store.read(&key1.fingerprint(), None, 10).unwrap();
        assert!(!read.intact);
        assert_eq!(read.problems.len(), 3);
        // The first story is still the one read back.
        let said: Vec<&str> = read.entries.iter().map(|e| e.summary.as_str()).collect();
        assert_eq!(said, ["make 1", "make 2", "make 3", "rm 4"]);
        // A new store over the same files holds the same.
        assert_eq!(Store::new(dir.path()).take(&key1, &[], 30), Ok(4));

        // A line whose hash is not its own is refused, and nothing kept.
        let forged = honest[3].replace("make 4", "make 5");
        assert!(store.take(&key2, &[forged], 30).is_err());
        assert_eq!(store.read(&key2.fingerprint(), None, 10).unwrap().total, 0);
        // Nor one another host signed: a witness keeps only what the host
        // it is keeping for signed, so one host cannot write another's
        // record.
        assert!(store.take(&key2, &honest[..1], 30).is_err());
        assert_eq!(store.read(&key2.fingerprint(), None, 10).unwrap().total, 0);
        assert_eq!(store.take(&key2, &log(&two, 1, "make")[..], 30), Ok(1));
        assert_eq!(store.read(&key1.fingerprint(), None, 10).unwrap().total, 4);

        // A witness that starts late, or misses some, says which.
        let theirs = log(&three, 4, "make");
        assert_eq!(store.take(&key3, &theirs[1..2], 40), Ok(2));
        assert_eq!(store.take(&key3, &theirs[3..], 40), Ok(4));
        let read = store.read(&key3.fingerprint(), None, 10).unwrap();
        assert_eq!(read.problems, ["entry 3 never came here"]);
        assert_eq!(read.total, 2);

        // What the witness answers is the newest line as it came, which
        // the host checks its own signature on.
        let (seq, line) = store.newest(&key1.fingerprint());
        let holds = Holds { seq, line };
        assert_eq!(holds.proved(&key1), Some(4));
        assert_eq!(holds.proved(&key2), None);
    }
}
