//! The host's audit log: which devices opened the screen, took it over,
//! logged in with SSH or used a kept shell. Append-only JSON lines, each
//! carrying the hash of the line before it, so a line changed or taken
//! out of the middle breaks the chain from there on. An entry says who
//! (the device, the key it proved, its tailnet node) and what, and is
//! written before it happens.
//!
//! The file lives on the host, so anything running as the host's user (an
//! SSH login here included) can rewrite all of it, and
//! lines cut from the end leave no trace. So each line is also handed to
//! the fleet's other hosts as it is written (`crate::witness`), which keep
//! it where this host cannot change it. An admin device reads both and
//! compares them.

use anyhow::Context;
pub use pace_network::witness::Entry;
use pace_network::{
    DevicePublic,
    witness::{GENESIS, Line, hash_of, signed_by},
};
use std::{
    fs,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

/// Makes the log file private to its owner: created mode 600 (on Windows,
/// an access list naming only the user, as the keys have), and narrowed
/// when it is wider.
fn make_private(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return pace_network::write_private(path, b"")
            .with_context(|| format!("cannot create {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)?.permissions().mode() & 0o777;
        if mode != 0o600 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .with_context(|| format!("cannot make {} private", path.display()))?;
            if mode & 0o077 != 0 {
                tracing::warn!(
                    "the audit log was open to other users (mode {mode:o}); it is mode 600 now"
                );
            }
        }
    }
    #[cfg(windows)]
    if !pace_network::key_file_readers(path)
        .map(|r| r.is_empty())
        .unwrap_or(true)
    {
        // Copied into a new private file and moved over the old one: the
        // access-list helper only creates files.
        let tmp = path.with_extension("jsonl.new");
        let _ = fs::remove_file(&tmp);
        pace_network::write_private(&tmp, &fs::read(path)?)?;
        fs::rename(&tmp, path)?;
        tracing::warn!("the audit log was readable by other users; it is private now");
    }
    Ok(())
}

pub struct AuditLog {
    path: PathBuf,
    seq: u64,
    last: String,
    /// This host's device key: every line it writes carries that key's
    /// signature, so a copy kept by another computer is evidence of what
    /// this host wrote, and a witness's word about what it holds can be
    /// checked against this host's own signature.
    identity: Arc<pace_network::Identity>,
    /// Told of each line written, so it is handed to the witnesses.
    witnessing: Option<Arc<crate::witness::Witnessing>>,
}

impl AuditLog {
    pub fn path(data_dir: &Path) -> PathBuf {
        pace_network::machine::service_dir(data_dir).join(pace_network::witness::LOG)
    }

    /// Opens the log, picking the chain up from its last line.
    pub fn open(data_dir: &Path, identity: Arc<pace_network::Identity>) -> anyhow::Result<Self> {
        let path = Self::path(data_dir);
        let dir = pace_network::machine::service_dir(data_dir);
        pace_network::machine::make_service_dir(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        make_private(&path)?;
        let (mut seq, mut last) = (0, GENESIS.to_owned());
        let file =
            fs::File::open(&path).with_context(|| format!("cannot read {}", path.display()))?;
        for line in std::io::BufReader::new(file).lines() {
            let line = line?;
            if let Ok(parsed) = serde_json::from_str::<Line>(&line) {
                seq = parsed.entry.seq;
                last = parsed.hash;
            }
        }
        Ok(Self {
            path,
            seq,
            last,
            identity,
            witnessing: None,
        })
    }

    /// Never numbers an entry at or below one a witness can show this
    /// host's own signature for. A log that ends below what a witness
    /// holds went backwards (lines cut from its end, or the file
    /// replaced): the next entry is numbered after the witness's newest,
    /// so it is kept there as a new entry that does not follow, and never
    /// mistaken for one already held or dropped as sent before.
    ///
    /// `holds` is what the witness said, and it is believed only as far as
    /// it can prove: the line it names must be one this host signed at
    /// that number. A witness is another computer, which may be the one
    /// that has been taken over; without the proof it could claim any
    /// number at all (`u64::MAX`, say) and leave this host numbering from
    /// nothing, its chain broken and every later entry looking to the
    /// others like one they already hold.
    pub fn not_below(&mut self, holds: &pace_network::witness::Holds) {
        let Some(seq) = holds.proved(&self.identity.public()) else {
            tracing::warn!(
                "a computer of the fleet says it holds this host's audit entries up to {}, and \
                 cannot show a line this host signed at that number: ignored",
                holds.seq
            );
            return;
        };
        if seq > self.seq {
            tracing::error!(
                "this host's audit log ends at entry {}, and another computer of the fleet \
                 holds entries up to {seq}, which this host signed: lines were removed from the \
                 log. Numbering goes on after {seq}",
                self.seq
            );
            self.seq = seq;
            if let Some(witnessing) = &self.witnessing {
                witnessing.wrote(self.seq);
            }
        }
    }

    /// Has every line written from now on handed to the witnesses.
    pub fn witnessed_by(&mut self, witnessing: Arc<crate::witness::Witnessing>) {
        witnessing.wrote(self.seq);
        self.witnessing = Some(witnessing);
    }

    /// Appends an entry and has it on disk before returning; `seq`, `time`
    /// and `prev` are filled in here, and every text field is capped
    /// ([`Entry::capped`]) before it is hashed, so no entry is too long
    /// for the message that hands it to a witness. Returns its `seq`.
    pub fn append(&mut self, entry: Entry) -> anyhow::Result<u64> {
        let mut entry = entry.capped();
        entry.seq = self.seq.saturating_add(1);
        entry.time = iso_time(pace_protocol::now_micros() / 1_000_000);
        entry.prev = self.last.clone();
        let hash = hash_of(&entry);
        // Signed with this host's device key, the one the roster gives
        // it: that signature is what makes a copy kept by another
        // computer evidence of what this host wrote.
        let signature = pace_network::witness::sign_line(&self.identity, entry.seq, &hash)
            .context("cannot sign a line of the audit log")?;
        let mut line = serde_json::to_string(&Line {
            entry,
            hash: hash.clone(),
            signature: Some(signature),
        })?;
        line.push('\n');
        if !self.path.exists() {
            make_private(&self.path)?;
        }
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.path)
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.sync_data())
            .with_context(|| format!("cannot write {}", self.path.display()))?;
        self.seq += 1;
        self.last = hash;
        if let Some(witnessing) = &self.witnessing {
            witnessing.wrote(self.seq);
        }
        Ok(self.seq)
    }
}

/// The log read back: each entry, and what is wrong with the chain.
pub struct Checked {
    pub lines: Vec<(String, Entry)>,
    pub broken: Vec<String>,
    /// `before` entries no `after` names: an action still running, one
    /// the host did not live to finish, or an `after` cut from the end.
    pub unfinished: Vec<u64>,
}

/// A line of the log that is no entry: a key this computer signed with
/// before an admin device replaced it. It lets the lines written under
/// that key still be checked after the log moved to a service and back.
/// What it names counts only if the fleet's roster says that key became
/// this computer's ([`Keys::of`]), so writing one proves nothing by itself.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct EarlierKey {
    earlier_key: String,
}

/// Whether a line of the log is an [`EarlierKey`] and no entry.
fn is_note(line: &str) -> bool {
    serde_json::from_str::<EarlierKey>(line).is_ok()
}

/// Appends a note of `key`, unless the log already has one. A log not
/// there yet has nothing signed by it.
pub fn note_earlier_key(path: &Path, key: &DevicePublic) -> std::io::Result<()> {
    let line = serde_json::to_string(&EarlierKey {
        earlier_key: key.to_base64(),
    })
    .expect("a note is plain data");
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if text.lines().any(|l| l == line) {
        return Ok(());
    }
    let mut file = fs::OpenOptions::new().append(true).open(path)?;
    if !text.is_empty() && !text.ends_with('\n') {
        file.write_all(b"\n")?;
    }
    file.write_all(format!("{line}\n").as_bytes())?;
    file.sync_data()
}

/// The keys a log's lines may be signed by.
pub struct Keys(Vec<DevicePublic>);

impl Keys {
    /// `key` alone.
    #[cfg(test)]
    pub fn only(key: &DevicePublic) -> Self {
        Self(vec![key.clone()])
    }

    /// `key`, and each earlier key the log names that the fleet's roster
    /// says became this one: the roster is signed by the fleet key, so a
    /// key added to the file by anyone else counts for nothing.
    pub fn of(
        path: &Path,
        key: &DevicePublic,
        roster: Option<&pace_network::fleet::Roster>,
    ) -> Self {
        let mut keys = vec![key.clone()];
        let (Some(roster), Ok(file)) = (roster, fs::File::open(path)) else {
            return Self(keys);
        };
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            let Ok(note) = serde_json::from_str::<EarlierKey>(&line) else {
                continue;
            };
            if let Some(earlier) = DevicePublic::from_base64(&note.earlier_key)
                && roster.key_became(&earlier.fingerprint(), &key.fingerprint())
                && !keys.contains(&earlier)
            {
                keys.push(earlier);
            }
        }
        Self(keys)
    }

    /// Whether a key of this computer's signed `line`, the log read in
    /// order: the key it holds now, or an earlier one for an entry before
    /// the first the key held now signed (`began`, set here). A key that
    /// was replaced signs nothing after its successor began, so a copy of
    /// it, which the service replaced it for fear of, cannot write entries
    /// that pass for this computer's later ones.
    fn signed(&self, line: &Line, began: &mut bool) -> bool {
        let Some((now, earlier)) = self.0.split_first() else {
            return false;
        };
        if signed_by(line, now) {
            *began = true;
            return true;
        }
        !*began && earlier.iter().any(|key| signed_by(line, key))
    }

    /// The earlier keys, as a reader is sent them: an admin device counts
    /// a line one signed only where its own roster says that key became
    /// this computer's.
    pub fn earlier(&self) -> Vec<String> {
        self.0
            .iter()
            .skip(1)
            .take(pace_protocol::control::MAX_AUDIT_EARLIER)
            .map(DevicePublic::to_base64)
            .collect()
    }
}

/// What is said of entries `key` did not sign: a log written over keeps
/// its chain of hashes, which anyone can compute, and only the signature
/// shows that this host did not write it. One sentence, however many.
fn unsigned_problem(unsigned: &[u64]) -> Option<String> {
    let first = unsigned.first()?;
    let shown: Vec<String> = unsigned.iter().take(8).map(u64::to_string).collect();
    Some(if unsigned.len() == 1 {
        format!("entry {first} is not signed by this computer's key: it was not written here")
    } else {
        format!(
            "{} entries are not signed by this computer's key, so they were not written here \
             (numbers {}{})",
            unsigned.len(),
            shown.join(", "),
            if unsigned.len() > shown.len() {
                ", …"
            } else {
                ""
            }
        )
    })
}

/// Reads the log at `path` and checks its chain, and each line's signature
/// against `key`, this host's own.
#[cfg(test)]
pub fn check(path: &Path, key: &DevicePublic) -> std::io::Result<Checked> {
    check_with(path, &Keys::only(key))
}

/// Reads the log and checks its chain, and each line's signature against
/// every key this computer has signed with.
pub fn check_with(path: &Path, keys: &Keys) -> std::io::Result<Checked> {
    let file = fs::File::open(path)?;
    let (mut prev, mut seq) = (GENESIS.to_owned(), 0u64);
    let (mut lines, mut broken, mut open) = (Vec::new(), Vec::new(), Vec::<u64>::new());
    let (mut unsigned, mut began) = (Vec::new(), false);
    for (n, line) in std::io::BufReader::new(file).lines().enumerate() {
        let line = line?;
        if is_note(&line) {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            broken.push(format!("line {} is not an audit entry", n + 1));
            continue;
        };
        let signed = keys.signed(&parsed, &mut began);
        let e = parsed.entry;
        if e.prev != prev || e.seq != seq + 1 {
            broken.push(format!(
                "entry {} does not follow entry {seq}: a line before it was changed, removed \
                 or inserted",
                e.seq
            ));
        }
        if hash_of(&e) != parsed.hash {
            broken.push(format!("entry {} was changed after it was written", e.seq));
        } else if !signed {
            unsigned.push(e.seq);
        }
        match (e.step.as_deref(), e.of) {
            (Some("before"), _) => open.push(e.seq),
            (Some("after"), Some(of)) => match open.iter().position(|s| *s == of) {
                Some(i) => {
                    open.remove(i);
                }
                None => broken.push(format!(
                    "entry {} ends action {of}, which has no start in the log",
                    e.seq
                )),
            },
            _ => {}
        }
        prev = parsed.hash;
        seq = e.seq;
        lines.push((line, e));
    }
    broken.extend(unsigned_problem(&unsigned));
    Ok(Checked {
        lines,
        broken,
        unfinished: open,
    })
}

/// A summary cut for a table row; `--json` has it whole.
fn short(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// `pace-host audit`: prints the log and checks its chain and signatures
/// against `key`, this host's. Fails when a line was changed, removed or
/// inserted, or was not signed here.
pub fn print(
    data_dir: &Path,
    key: &DevicePublic,
    roster: Option<&pace_network::fleet::Roster>,
    json: bool,
) -> anyhow::Result<()> {
    let path = AuditLog::path(data_dir);
    let checked = match check_with(&path, &Keys::of(&path, key, roster)) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "Nothing is in this computer's audit log yet ({}).",
                path.display()
            );
            return Ok(());
        }
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", path.display())),
    };
    for (line, e) in &checked.lines {
        if json {
            println!("{line}");
            continue;
        }
        let step = match (e.step.as_deref(), e.of) {
            (Some("before"), _) => "start".to_owned(),
            (Some("after"), Some(of)) => format!("end {of}"),
            _ => String::new(),
        };
        // Text from a file anything running here can write: nothing in it
        // may move the cursor or print lines of its own.
        use pace_protocol::text::shown;
        println!(
            "{:>4} {} {:<7} {:<10} {:<8} {:<11} {} -> {}",
            e.seq,
            shown(&e.time),
            step,
            short(&shown(&e.device), 16),
            shown(&e.node),
            shown(&e.action),
            short(&shown(&e.summary), 120),
            shown(&e.result)
        );
    }
    let total = checked.lines.len();
    if !checked.unfinished.is_empty() {
        eprintln!(
            "Started with no end in the log (still running, the computer stopped, or the end was \
             removed): {}",
            checked
                .unfinished
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if checked.broken.is_empty() {
        eprintln!(
            "{}; the hash chain and this computer's signatures are intact ({}). The \
             log lives on this computer: anything running as its user with its key can rewrite \
             all of it, which is why the fleet's other computers keep each line too. An admin \
             device compares them: `pace activity`.",
            pace_protocol::text::count(total, "entry"),
            path.display()
        );
        Ok(())
    } else {
        if json {
            let marker = serde_json::json!({ "pace_audit_broken": checked.broken });
            println!("{marker}");
        }
        for b in &checked.broken {
            eprintln!("BROKEN: {b}");
        }
        anyhow::bail!("the audit log at {} has been tampered with", path.display())
    }
}

/// The newest `limit` entries before `before` (all when `None`), oldest
/// first, as a reader is sent them; how many the log holds; whether its
/// chain and its signatures by `key`, this host's, are intact. The file
/// is read through once, holding no more than `limit` entries.
#[cfg(test)]
pub fn tail(
    path: &Path,
    key: &DevicePublic,
    before: Option<u64>,
    limit: usize,
) -> std::io::Result<pace_network::audit::Entries> {
    tail_with(path, &Keys::only(key), before, limit)
}

/// The newest `limit` entries before `before` (all when `None`), oldest
/// first, as a reader is sent them; how many the log holds; whether its
/// chain and its signatures by `keys` are intact. The file is read through
/// once, holding no more than `limit` entries.
pub fn tail_with(
    path: &Path,
    keys: &Keys,
    before: Option<u64>,
    limit: usize,
) -> std::io::Result<pace_network::audit::Entries> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(pace_network::audit::Entries {
                entries: Vec::new(),
                total: 0,
                intact: true,
                problems: Vec::new(),
                signer: None,
                earlier: keys.earlier(),
            });
        }
        Err(e) => return Err(e),
    };
    let (mut prev, mut seq, mut total) = (GENESIS.to_owned(), 0u64, 0u64);
    let (mut problems, mut unsigned, mut began) = (Vec::new(), Vec::new(), false);
    let mut kept = std::collections::VecDeque::with_capacity(limit);
    for (n, line) in std::io::BufReader::new(file).lines().enumerate() {
        let line = line?;
        if is_note(&line) {
            continue;
        }
        let Ok(parsed) = serde_json::from_str::<Line>(&line) else {
            problems.push(format!("line {} is not an audit entry", n + 1));
            continue;
        };
        if parsed.entry.prev != prev || parsed.entry.seq != seq + 1 {
            problems.push(format!(
                "entry {} does not follow entry {seq}: a line before it was changed, removed \
                 or inserted",
                parsed.entry.seq
            ));
        }
        if hash_of(&parsed.entry) != parsed.hash {
            problems.push(format!(
                "entry {} was changed after it was written",
                parsed.entry.seq
            ));
        } else if !keys.signed(&parsed, &mut began) {
            unsigned.push(parsed.entry.seq);
        }
        prev = parsed.hash.clone();
        seq = parsed.entry.seq;
        total += 1;
        if before.is_some_and(|b| seq >= b) || limit == 0 {
            continue;
        }
        if kept.len() == limit {
            kept.pop_front();
        }
        kept.push_back(pace_network::witness::to_reader(parsed));
    }
    // First, so a log written over says so within the problems a reader
    // is told of, however many of its lines disagree in other ways.
    if let Some(said) = unsigned_problem(&unsigned) {
        problems.insert(0, said);
    }
    problems.truncate(MAX_PROBLEMS);
    Ok(pace_network::audit::Entries {
        entries: kept.into(),
        total,
        intact: problems.is_empty(),
        problems,
        // A host's own log needs no key beside it: the reader is talking
        // to that host on a connection pinned to the very key the roster
        // gives it. The signatures travel all the same, so a reader can
        // check them, and so a copy of this file proves who wrote it.
        signer: None,
        earlier: keys.earlier(),
    })
}

/// Most problems a reader is told of in words; `intact` says the rest.
const MAX_PROBLEMS: usize = 20;

/// One reader at a time per host: each read goes through the whole file.
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Answers an admin device asking for this host's audit
/// log, or for what this host keeps of another's as its witness
/// (`pace_network::audit`), on the connection its fleet exchange named
/// `audit`: one read after another, until the reader closes.
pub async fn serve_read(
    conn: pace_network::quinn::Connection,
    fleet: pace_network::fleet::FleetDir,
    own: pace_network::Fingerprint,
    key: DevicePublic,
    data_dir: PathBuf,
    store: Arc<pace_network::witness::Store>,
) {
    let peer = conn.remote_address();
    let served = async {
        while let Some(request) = pace_network::audit::receive(&conn, &fleet, own).await? {
            let _one = READING.lock().await;
            let path = AuditLog::path(&data_dir);
            let (before, limit, of) = (request.before, request.limit as usize, request.of);
            let (store, key) = (store.clone(), key.clone());
            let roster = fleet.load().ok().flatten().map(|f| f.roster);
            let entries = tokio::task::spawn_blocking(move || match of {
                None => tail_with(
                    &path,
                    &Keys::of(&path, &key, roster.as_ref()),
                    before,
                    limit,
                ),
                Some(source) => store.read(&source, before, limit).map(|mut read| {
                    read.problems.truncate(MAX_PROBLEMS);
                    read
                }),
            })
            .await
            .map_err(|e| pace_network::NetError::Control(e.to_string()))?
            .map_err(|e| {
                pace_network::NetError::Control(format!("cannot read the audit log: {e}"))
            })?;
            tracing::info!(
                %peer,
                "an admin device read {} audit entries{}",
                entries.entries.len(),
                of.map_or_else(String::new, |k| format!(" kept here for {k}"))
            );
            request.reply(entries).await?;
        }
        Ok::<_, pace_network::NetError>(())
    };
    match tokio::time::timeout(std::time::Duration::from_secs(30), served).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!(%peer, "refused an audit read: {e}"),
        Err(_) => tracing::warn!(%peer, "an audit read took too long"),
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), conn.closed()).await;
}

/// The lines of the log at `path` numbered above `after` that `signer`
/// signed, with their numbers, read from `offset` on: at most `most` of
/// them, or fewer when they pass `bytes` together. `offset` moves past
/// what was read, so the next call goes on from there; a file that shrank
/// is read from its start again.
///
/// A witness keeps only lines the key it keeps for signed, and refuses a
/// message with any other. So a line that key did not sign is never
/// sent: one written into the file by something without the key would
/// otherwise stop every line after it from leaving this host, and the
/// lines an earlier key of this computer signed are kept by the witnesses
/// under that key. The witnesses' copies show the gap a skipped line
/// leaves.
pub fn lines_after(
    path: &Path,
    signer: &DevicePublic,
    after: u64,
    offset: &mut u64,
    most: usize,
    bytes: usize,
) -> std::io::Result<Vec<(u64, String)>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    if file.metadata()?.len() < *offset {
        *offset = 0;
    }
    file.seek(SeekFrom::Start(*offset))?;
    let mut reader = std::io::BufReader::new(file.take(64 << 20));
    let (mut out, mut size) = (Vec::new(), 0);
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        // A line still being written has no end yet: next time.
        if read == 0 || !line.ends_with('\n') {
            break;
        }
        *offset += read as u64;
        let text = line.trim_end();
        let Some(parsed) = pace_network::witness::parse(text) else {
            continue;
        };
        if parsed.entry.seq <= after || !signed_by(&parsed, signer) {
            continue;
        }
        size += text.len();
        out.push((parsed.entry.seq, text.to_owned()));
        if out.len() >= most || size >= bytes {
            break;
        }
    }
    Ok(out)
}

/// `YYYY-MM-DDTHH:MM:SSZ` from seconds since the Unix epoch.
fn iso_time(secs: u64) -> String {
    let date = pace_network::date_time(secs);
    // date_time gives "YYYY-MM-DD HH:MM UTC"; add the seconds.
    format!("{}T{}:{:02}Z", &date[..10], &date[11..16], secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pace-audit-{name}-{}-{}",
            std::process::id(),
            pace_protocol::now_micros()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A host key for the log to sign its lines with.
    fn host_key() -> Arc<pace_network::Identity> {
        Arc::new(pace_network::Identity::generate().unwrap())
    }

    fn open(dir: &Path, identity: &Arc<pace_network::Identity>) -> AuditLog {
        AuditLog::open(dir, identity.clone()).unwrap()
    }

    /// What a witness that really holds entry `seq` of `log` answers: the
    /// line as the host wrote it, out of the log's own file.
    fn holds(path: &Path, seq: u64) -> pace_network::witness::Holds {
        let line = fs::read_to_string(path)
            .unwrap()
            .lines()
            .find(|l| pace_network::witness::parse(l).is_some_and(|p| p.entry.seq == seq))
            .map(str::to_owned);
        pace_network::witness::Holds { seq, line }
    }

    /// Lines signed by a computer's earlier key still check out after an
    /// admin device replaced it, and only for the key the fleet's signed
    /// roster says became this one: a note added to the file proves nothing.
    #[test]
    fn an_earlier_key_counts_only_if_the_roster_says_it_became_this_one() {
        use pace_network::fleet::{Role, Roster};
        let dir = scratch("earlier-key");
        let (old, new, stranger) = (host_key(), host_key(), host_key());
        open(&dir, &old)
            .append(entry(None, None, "under the old key"))
            .unwrap();
        let path = AuditLog::path(&dir);
        note_earlier_key(&path, &old.public()).unwrap();
        // Once is enough, however many times the host starts.
        note_earlier_key(&path, &old.public()).unwrap();
        assert_eq!(
            fs::read_to_string(&path)
                .unwrap()
                .matches("earlier_key")
                .count(),
            1
        );
        open(&dir, &new)
            .append(entry(None, None, "under the new key"))
            .unwrap();

        let mut roster = Roster::new();
        roster.version = 1;
        roster
            .enroll("desk", Role::Host, old.fingerprint(), None, 0)
            .unwrap();
        let broken = |roster: Option<&Roster>| {
            check_with(&path, &Keys::of(&path, &new.public(), roster))
                .unwrap()
                .broken
        };
        assert!(
            !broken(None).is_empty(),
            "no roster vouches for the old key"
        );
        assert!(
            !broken(Some(&roster)).is_empty(),
            "this roster has no key change"
        );
        roster.rekey("desk", new.fingerprint(), 0).unwrap();
        assert_eq!(broken(Some(&roster)), Vec::<String>::new());
        let read = tail_with(
            &path,
            &Keys::of(&path, &new.public(), Some(&roster)),
            None,
            10,
        );
        assert!(read.unwrap().intact);

        // The earlier key, once the new one began: not this computer's.
        let late = scratch("earlier-key-late");
        fs::copy(&path, AuditLog::path(&late)).unwrap();
        open(&late, &old)
            .append(entry(None, None, "with a copy of the old key"))
            .unwrap();
        let late = AuditLog::path(&late);
        let checked = check_with(&late, &Keys::of(&late, &new.public(), Some(&roster))).unwrap();
        assert!(
            checked
                .broken
                .iter()
                .any(|b| b.contains("entry 3 is not signed")),
            "{:?}",
            checked.broken
        );

        // A line by another key, with a note naming that key: still not
        // this computer's.
        open(&dir, &stranger)
            .append(entry(None, None, "written over"))
            .unwrap();
        note_earlier_key(&path, &stranger.public()).unwrap();
        assert!(!broken(Some(&roster)).is_empty());
    }

    /// A computer that leaves its fleet and joins again with new keys:
    /// nothing the next fleet signs names the key set aside, so its lines
    /// cannot be this computer's anymore. The log goes aside with that
    /// key, where it still checks out against it, and the next one starts
    /// at entry 1 under the new key. Whatever the new log holds that the
    /// new key did not sign is still reported, and still never handed to
    /// a witness, which would refuse it and every line after it.
    #[test]
    fn leaving_sets_the_log_aside_with_its_key_and_the_next_one_starts_again() {
        use pace_network::{Identity, KeyUse, witness::Store};
        let dir = scratch("leave");
        let paths = pace_cli::Paths::new(Some(dir.clone())).unwrap();
        pace_cli::init(&paths, Some("desk".into())).unwrap();
        let host = paths.host_key.parent().unwrap().to_path_buf();
        let old = Arc::new(Identity::load_or_create_for(&paths.host_key, KeyUse::Host).unwrap());
        open(&host, &old)
            .append(entry(None, None, "in the first fleet"))
            .unwrap();
        // What this computer keeps of another's log, as its witness.
        let (other, elsewhere) = (host_key(), scratch("leave-other"));
        open(&elsewhere, &other)
            .append(entry(None, None, "theirs"))
            .unwrap();
        let theirs = fs::read_to_string(AuditLog::path(&elsewhere)).unwrap();
        let store = |dir: &Path| Store::new(&pace_network::machine::service_dir(dir));
        store(&host)
            .take(&other.public(), &[theirs.trim_end().to_owned()], 1)
            .unwrap();

        let aside = pace_cli::leave(&paths).unwrap();
        let kept = aside.join("host-audit.jsonl");
        let set_aside = Identity::load_for(&aside.join("host-device-key.pem"), KeyUse::Host)
            .unwrap()
            .unwrap();
        assert_eq!(set_aside.fingerprint(), old.fingerprint());
        assert_eq!(
            check(&kept, &old.public()).unwrap().broken,
            Vec::<String>::new()
        );
        assert!(!AuditLog::path(&host).exists());
        // The copies it kept as that fleet's witness go aside too.
        assert_eq!(store(&host).newest(&other.fingerprint()).0, 0);
        let copies = fs::read_dir(aside.join("host-witness")).unwrap();
        assert!(
            copies
                .flatten()
                .any(|f| f.file_name().to_string_lossy().ends_with(".jsonl"))
        );

        // Joined again: a new key, and a log of its own from entry 1.
        let new = Arc::new(Identity::load_or_create_for(&paths.host_key, KeyUse::Host).unwrap());
        assert_ne!(new.fingerprint(), old.fingerprint());
        let path = AuditLog::path(&host);
        assert_eq!(
            open(&host, &new)
                .append(entry(None, None, "in the next fleet"))
                .unwrap(),
            1
        );
        assert_eq!(
            check(&path, &new.public()).unwrap().broken,
            Vec::<String>::new()
        );
        assert!(tail(&path, &new.public(), None, 10).unwrap().intact);

        // A line written in by something without the key: reported, and
        // the witnesses are still handed the lines after it.
        open(&host, &host_key())
            .append(entry(None, None, "written in"))
            .unwrap();
        open(&host, &new)
            .append(entry(None, None, "after it"))
            .unwrap();
        let read = tail(&path, &new.public(), None, 10).unwrap();
        assert!(!read.intact && read.problems[0].contains("not signed"));
        let sent: Vec<u64> = lines_after(&path, &new.public(), 0, &mut 0, 64, 256 << 10)
            .unwrap()
            .into_iter()
            .map(|(seq, _)| seq)
            .collect();
        assert_eq!(sent, [1, 3]);
        // And a line changed after it was written.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replacen("in the next fleet", "nothing", 1)).unwrap();
        assert!(
            check(&path, &new.public())
                .unwrap()
                .broken
                .iter()
                .any(|b| b == "entry 1 was changed after it was written")
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&elsewhere);
    }

    fn entry(step: Option<&str>, of: Option<u64>, summary: &str) -> Entry {
        Entry {
            device: "buildbox".into(),
            node: "buildbox".into(),
            action: "click".into(),
            summary: summary.into(),
            result: "starting".into(),
            step: step.map(str::to_owned),
            of,
            ..Entry::default()
        }
    }

    #[test]
    fn the_chain_covers_both_halves_of_an_action() {
        let dir = scratch("chain");
        let identity = host_key();
        let mut log = open(&dir, &identity);
        let before = log.append(entry(Some("before"), None, "uname -a")).unwrap();
        log.append(entry(Some("after"), Some(before), "")).unwrap();
        let path = AuditLog::path(&dir);
        let checked = check(&path, &identity.public()).unwrap();
        assert!(checked.broken.is_empty(), "{:?}", checked.broken);
        assert!(checked.unfinished.is_empty());

        // Rewriting what was about to run breaks the chain.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.replacen("uname -a", "true", 1)).unwrap();
        assert!(!check(&path, &identity.public()).unwrap().broken.is_empty());

        // Dropping the end of an action leaves it shown as unfinished.
        let first = text.lines().next().unwrap().to_owned() + "\n";
        fs::write(&path, first).unwrap();
        assert_eq!(
            check(&path, &identity.public()).unwrap().unfinished,
            vec![before]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// A log written over by something that does not hold the host's key:
    /// numbered and chained as a log is, its hashes right, and signed by
    /// nobody or by another key. The hashes alone cannot tell.
    #[test]
    fn a_log_written_over_without_the_key_is_broken() {
        let dir = scratch("unsigned");
        let identity = host_key();
        let mut log = open(&dir, &identity);
        log.append(entry(None, None, "real")).unwrap();
        log.append(entry(None, None, "also real")).unwrap();
        let path = AuditLog::path(&dir);
        assert!(check(&path, &identity.public()).unwrap().broken.is_empty());
        let intact = tail(&path, &identity.public(), None, 10).unwrap();
        assert!(intact.intact, "{:?}", intact.problems);

        let other = host_key();
        for signer in [None, Some(&other)] {
            let (mut prev, mut text) = (GENESIS.to_owned(), String::new());
            for seq in 1..=2 {
                let mut e = entry(None, None, "forged");
                e.seq = seq;
                e.time = "2026-11-21T00:00:00Z".into();
                e.prev = prev;
                let hash = hash_of(&e);
                let signature =
                    signer.map(|k| pace_network::witness::sign_line(k, seq, &hash).unwrap());
                prev = hash.clone();
                text += &serde_json::to_string(&Line {
                    entry: e,
                    hash,
                    signature,
                })
                .unwrap();
                text.push('\n');
            }
            fs::write(&path, text).unwrap();
            let checked = check(&path, &identity.public()).unwrap();
            assert!(
                checked.broken.iter().any(|b| b.contains("not signed")),
                "{:?}",
                checked.broken
            );
            assert!(print(&dir, &identity.public(), None, false).is_err());
            let read = tail(&path, &identity.public(), None, 10).unwrap();
            assert!(!read.intact);
            assert!(
                read.problems[0].contains("not signed"),
                "{:?}",
                read.problems
            );
        }
        let _ = fs::remove_dir_all(&dir);
    }

    /// A log cut short never gives a new entry a number another computer
    /// already holds: the new entry would be taken for the old one. And
    /// only a witness that can show a line this host signed moves the
    /// numbering, since a witness is another computer, which may be the
    /// one that has been taken over.
    #[test]
    fn only_a_proved_witness_moves_the_numbering() {
        let dir = scratch("backwards");
        let identity = host_key();
        let mut log = open(&dir, &identity);
        for _ in 0..3 {
            log.append(entry(None, None, "make")).unwrap();
        }
        let path = AuditLog::path(&dir);
        let proof = holds(&path, 3);
        // Its last two lines are cut, and the host starts again.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, text.lines().next().unwrap().to_owned() + "\n").unwrap();
        let mut log = open(&dir, &identity);

        // A witness that claims a number without a line this host signed
        // proves nothing, whatever it claims: the numbering stays.
        for claim in [
            pace_network::witness::Holds {
                seq: u64::MAX,
                line: None,
            },
            pace_network::witness::Holds {
                seq: u64::MAX,
                line: proof.line.clone(),
            },
            pace_network::witness::Holds {
                seq: 3,
                line: Some("not a line".into()),
            },
            // Another computer's signature over a line of its own.
            holds(
                &{
                    let other = scratch("elsewhere");
                    let mut theirs = open(&other, &host_key());
                    for _ in 0..3 {
                        theirs.append(entry(None, None, "make")).unwrap();
                    }
                    AuditLog::path(&other)
                },
                3,
            ),
        ] {
            log.not_below(&claim);
            assert_eq!(log.append(entry(None, None, "next")).unwrap(), 2);
            // Put the log back as it was for the next claim.
            fs::write(&path, text.lines().next().unwrap().to_owned() + "\n").unwrap();
            log = open(&dir, &identity);
        }

        // A witness that shows the line: the numbering goes on after it.
        log.not_below(&proof);
        assert_eq!(log.append(entry(None, None, "after")).unwrap(), 4);
        // The log itself shows the hole, and a witness that holds less
        // changes nothing.
        assert!(!check(&path, &identity.public()).unwrap().broken.is_empty());
        log.not_below(&holds(&path, 1));
        assert_eq!(log.append(entry(None, None, "again")).unwrap(), 5);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Unix only: Windows has no read-only mode bits to take away.
    #[cfg(unix)]
    #[test]
    fn a_log_that_cannot_be_written_refuses_the_entry() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("readonly");
        let identity = host_key();
        let mut log = open(&dir, &identity);
        let path = AuditLog::path(&dir);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        // Root bypasses 0o400 in container CI runs; still verify permission tightening below.
        // SAFETY: geteuid has no arguments and cannot fail.
        if unsafe { libc::geteuid() } != 0 {
            assert!(log.append(entry(Some("before"), None, "rm -rf ~")).is_err());
        }
        // Opening it again makes it private, and writable by its owner.
        let mut log = open(&dir, &identity);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(log.append(entry(None, None, "")).is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        open(&dir, &identity);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// No entry can make a line too long to hand to a witness: one used
    /// to stop this host's record at that line for as long as it ran.
    #[test]
    fn no_entry_is_too_long_to_hand_to_a_witness() {
        use pace_network::witness::{MAX_LINE, MAX_SUMMARY};
        let dir = scratch("huge");
        let identity = host_key();
        let mut log = open(&dir, &identity);
        let path = AuditLog::path(&dir);
        let long = "A".repeat(4 << 20);
        let seq = log
            .append(Entry {
                summary: long.clone(),
                result: format!("failed: cannot read {long}"),
                node: long.clone(),
                device: long.clone(),
                ..entry(Some("before"), None, "")
            })
            .unwrap();
        let written = fs::read_to_string(&path).unwrap();
        let line = written.lines().next_back().unwrap();
        assert!(
            line.len() < MAX_LINE,
            "a line of {} bytes is past the {MAX_LINE} a witness takes",
            line.len()
        );
        assert!(line.len() < pace_protocol::control::MAX_MESSAGE);
        // The chain still holds, and the entry still names the argument
        // it was given: its start, its length and its hash.
        assert!(check(&path, &identity.public()).unwrap().broken.is_empty());
        let kept = pace_network::witness::parse(line).unwrap().entry;
        assert_eq!(kept.seq, seq);
        assert!(kept.summary.starts_with("AAAA"));
        assert!(kept.summary.len() <= MAX_SUMMARY + 200);
        assert!(
            kept.summary
                .contains(&format!("{} bytes in all", long.len()))
        );
        assert!(
            kept.summary
                .contains(&hex::encode(Sha256::digest(long.as_bytes())))
        );
        // And it is sendable: `lines_after` gives it to the witnesses.
        let mut offset = 0;
        let read = lines_after(&path, &identity.public(), 0, &mut offset, 64, 256 << 10).unwrap();
        assert_eq!(read.len(), 1);
        assert!(read[0].1.len() < MAX_LINE);
        let _ = fs::remove_dir_all(&dir);
    }
}
