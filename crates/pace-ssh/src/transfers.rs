//! Downloads and uploads between this device and a computer's files.
//!
//! Each computer has one worker on the background runtime with an SFTP
//! connection of its own, apart from the Files tabs' browsing, so a large
//! transfer never slows a listing; it takes one transfer at a time, in
//! the order they were asked for, and the rest wait. A transfer goes on
//! while its tab is closed or another is shown.
//!
//! A file is written under a partial name beside where it goes
//! (`.report.pdf.pace-remote-part`) and moved into place when whole, so a
//! half-written file never stands under its real name, and what was
//! there stays until the new one is complete. When the connection drops,
//! the worker reconnects by itself and carries on from what the partial
//! file holds, once it has checked that the original has not changed
//! since this transfer began (its size and modified time); if it has,
//! that file starts again from its beginning, and the transfer says so.
//!
//! What a host lists is not trusted to name anything here: each name is
//! made a plain name inside the folder chosen (`pace_ssh::files::local`),
//! links inside a folder are left out rather than followed, and nothing
//! downloaded is opened or run.

use crate::{
    files::{self as sftp, FileError, Files, Kind, local},
    names,
    place::{self, Place},
    times,
    words::{self, size_words},
};
use pace_network::lock::Locked;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc};

/// The most files one transfer takes: a folder larger than this is
/// refused before anything moves.
const PLAN_MAX: usize = 1_000_000;
/// The most bytes a download's plan holds: its names and paths, and what
/// keeps them ([`kept`]).
const PLAN_BYTES: usize = 2 * sftp::WALK_BYTES;
/// What the allocator takes for a block of its own beside what is in it,
/// near enough: a one-byte name costs this much, not one byte.
const BLOCK: usize = 32;

/// What one entry of a plan holds, counted as it is kept: `fixed` bytes in
/// place, and a block of the heap for each string, of `strings` bytes.
fn kept(fixed: usize, strings: &[usize]) -> usize {
    fixed + strings.iter().map(|n| n + BLOCK).sum::<usize>()
}

/// Which way a transfer goes, and where to.
#[derive(Clone, Debug)]
pub enum Way {
    /// To this folder on this device.
    Down(PathBuf),
    /// To this folder on the computer.
    Up(String),
}

/// What to do about a name that is already where a file is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Put the new one in its place.
    Replace,
    /// Keep both, the new one under another name.
    KeepBoth,
    /// Leave what is there, and do not carry this one.
    Skip,
}

/// A question a transfer is waiting on.
#[derive(Clone, Debug)]
pub struct Clash {
    /// The name, as drawn.
    pub name: String,
    /// Where it is, as drawn: "Downloads", "/home/you/site".
    pub place: String,
    /// One is a folder and the other a file: it cannot be replaced.
    pub mismatch: bool,
    /// How many names clash in this transfer, this one included.
    pub count: usize,
}

/// Where a transfer is.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    /// In line behind the computer's other transfers.
    Waiting,
    /// Reading what the folders hold.
    Preparing,
    /// Bytes are moving.
    Moving,
    /// A name is already there: see [`Job::clash`].
    Asking,
    /// The connection dropped: it goes on by itself when the computer
    /// answers again.
    Reconnecting {
        /// Since when, as the kit's clock shows it.
        since: String,
        /// Why, in words for the person.
        why: String,
    },
    /// Everything arrived.
    Done,
    /// It stopped on an error.
    Failed {
        /// What failed, in a few words.
        title: String,
        /// Why, and what the person can do.
        detail: String,
    },
    /// The person stopped it. Its partial file is removed; trying again
    /// sends what did not arrive.
    Canceled,
}

/// How far a transfer has come.
#[derive(Clone, Debug)]
pub struct Progress {
    /// Where it is.
    pub phase: Phase,
    /// Bytes carried so far.
    pub bytes: u64,
    /// Bytes in all, once counted.
    pub total: u64,
    /// Files carried so far.
    pub files: usize,
    /// Files in all, once counted.
    pub files_total: usize,
    /// Bytes a second, smoothed.
    pub rate: f64,
    /// The file on its way, as drawn.
    pub current: String,
    /// Its path on the computer, for its row in a file list.
    pub current_path: Option<String>,
    /// What happened that the person should know: links left out, a file
    /// that changed and started over.
    pub notes: Vec<String>,
    /// Where a download's first item landed, for Show in Folder.
    pub saved: Option<PathBuf>,
    /// How long it took, once done: from when files began to move, so a
    /// question about a name is not counted.
    pub took: Option<Duration>,
    /// When files began to move.
    pub moving_since: Option<Instant>,
}

impl Progress {
    /// The line under a transfer's name, the same in every app: where it
    /// is, how far it has come, or how it ended. `way` is where it goes;
    /// `host` the computer, as the app shows it.
    pub fn line(&self, way: &Way, host: &str) -> String {
        let files = |n: usize| pace_protocol::text::count(n, "file");
        match &self.phase {
            Phase::Waiting => "Waiting for the transfer before it.".into(),
            Phase::Preparing => "Reading what the folders hold…".into(),
            Phase::Asking => "Waiting for your answer about a name.".into(),
            Phase::Reconnecting { since, why } => format!(
                "Reconnecting to {host} since {since}. {why} It carries on from {} once it's \
                 back.",
                size_words(self.bytes)
            ),
            Phase::Moving => {
                let mut w = format!("{} of {}", size_words(self.bytes), size_words(self.total));
                if self.files_total > 1 {
                    let at = (self.files + 1).min(self.files_total);
                    w.push_str(&format!(" \u{b7} {at} of {}", files(self.files_total)));
                }
                if self.rate > 1.0 {
                    let left = self.total.saturating_sub(self.bytes) as f64 / self.rate;
                    w.push_str(&format!(
                        " \u{b7} {}/s \u{b7} {} left",
                        size_words(self.rate as u64),
                        duration_words(left)
                    ));
                }
                w
            }
            Phase::Done if self.files == 0 => "Done: nothing needed sending.".into(),
            Phase::Done => {
                let took = self.took.map_or(0.0, |d| d.as_secs_f64());
                let rate = if took > 0.5 && self.bytes >= 1_000_000 {
                    format!(" at {}/s", size_words((self.bytes as f64 / took) as u64))
                } else {
                    String::new()
                };
                let to = match way {
                    Way::Down(dir) => dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| dir.display().to_string()),
                    Way::Up(dir) => sftp::shown_name(dir),
                };
                format!(
                    "Done: {}, {} to {to}{rate}.",
                    files(self.files),
                    size_words(self.bytes)
                )
            }
            Phase::Failed { title, detail } => format!("{title}. {detail}"),
            // The file it was on is removed; the ones that arrived stay.
            Phase::Canceled if self.files_total > 1 => {
                "Canceled. Try Again sends the files that didn't arrive.".into()
            }
            Phase::Canceled => "Canceled. Try Again starts it over.".into(),
        }
    }
}

/// A time left, as a transfer says it: "40 s", "3 min", "1 h 20 min".
fn duration_words(secs: f64) -> String {
    let s = secs.round() as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s.div_ceil(60)),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// One download or upload: what was chosen, where it goes, and how far it
/// has come.
pub struct Job {
    /// Its number among this app's transfers.
    pub id: u64,
    /// The computer, by its name in the fleet.
    pub member: String,
    /// Which way it goes, and where to.
    pub way: Way,
    /// Paths on the computer (a download) or here (an upload), as chosen.
    /// A path here is the text [`names::from_os`] makes of it, so one that
    /// is not UTF-8 stays the same path.
    pub sources: Vec<String>,
    /// What it is called in the list: a name, or "3 items".
    pub title: String,
    /// How far it has come. Read it with [`Job::progress`].
    pub progress: Mutex<Progress>,
    /// The name it is asking about, while it is [`Phase::Asking`].
    pub clash: Mutex<Option<Clash>>,
    answer: Mutex<Option<(Choice, bool)>>,
    cancel: AtomicBool,
    wake: Notify,
    /// Each file's size and modified time when this transfer first sent
    /// it: a partial file is carried on only while they still hold.
    seen: Mutex<HashMap<String, (u64, Option<u64>)>>,
    /// Files finished, so a retry or a reconnect does not send them again.
    finished: Mutex<HashSet<String>>,
    /// Names decided on, for a retry.
    decided: Mutex<HashMap<String, Choice>>,
    /// The free name Keep Both chose for each, so a reconnect or a retry
    /// carries on into the same file rather than choosing another.
    kept_names: Mutex<HashMap<String, String>>,
    /// Folders this transfer made, where they landed (names joined by
    /// `/`): only these take the original's modified time. One that was
    /// already there and was merged into did change now.
    made: Mutex<HashSet<String>>,
}

impl Job {
    /// How far it has come, as of now.
    pub fn progress(&self) -> Progress {
        self.progress.locked().clone()
    }

    /// Stops it at the next piece. What it carried stays, for trying again.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    fn canceled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The person's answer to [`Job::clash`]: a choice, and whether it
    /// holds for every name that clashes in this transfer.
    pub fn answer(&self, choice: Choice, all: bool) {
        *self.answer.locked() = Some((choice, all));
        *self.clash.locked() = None;
        self.wake.notify_one();
    }

    /// Whether it is over: done, failed or canceled.
    pub fn finished(&self) -> bool {
        matches!(
            self.progress.locked().phase,
            Phase::Done | Phase::Failed { .. } | Phase::Canceled
        )
    }

    fn set(&self, env: &dyn Place, f: impl FnOnce(&mut Progress)) {
        f(&mut self.progress.locked());
        env.changed();
    }
}

/// A computer's worker: how it is reached, and its queue.
type Worker = (Arc<dyn Place>, mpsc::UnboundedSender<Arc<Job>>);

/// Every transfer this app started, and each computer's worker.
#[derive(Default)]
pub struct Transfers {
    /// Every transfer, oldest first.
    pub jobs: Vec<Arc<Job>>,
    workers: HashMap<String, Worker>,
    next: u64,
    /// The Transfers strip shows.
    pub shown: bool,
    /// The person folded (false) or unfolded (true) the strip; until then
    /// it is unfolded while anything moves or failed, and one line when
    /// all is done.
    pub unfolded: Option<bool>,
    /// Folders on a computer an upload changed: a Files tab showing one
    /// lists it again.
    pub touched: Arc<Mutex<Vec<(String, String)>>>,
}

impl Transfers {
    /// Adds a transfer to `place`'s queue, and returns it. `rt` runs
    /// that computer's worker.
    pub fn add(
        &mut self,
        place: Arc<dyn Place>,
        rt: &tokio::runtime::Handle,
        way: Way,
        sources: Vec<String>,
    ) -> Arc<Job> {
        let title = match sources.as_slice() {
            [one] => match &way {
                Way::Down(_) => sftp::shown_name(sftp::file_name(one)),
                Way::Up(_) => Path::new(&names::to_os(one))
                    .file_name()
                    .map(|n| sftp::shown_name(&names::from_os(n)))
                    .unwrap_or_else(|| sftp::shown_name(one)),
            },
            many => format!("{} items", many.len()),
        };
        self.next += 1;
        let job = Arc::new(Job {
            id: self.next,
            member: place.member().to_owned(),
            way,
            sources,
            title,
            progress: Mutex::new(Progress {
                phase: Phase::Waiting,
                bytes: 0,
                total: 0,
                files: 0,
                files_total: 0,
                rate: 0.0,
                current: String::new(),
                current_path: None,
                notes: Vec::new(),
                saved: None,
                took: None,
                moving_since: None,
            }),
            clash: Mutex::new(None),
            answer: Mutex::new(None),
            cancel: AtomicBool::new(false),
            wake: Notify::new(),
            seen: Mutex::default(),
            finished: Mutex::default(),
            decided: Mutex::default(),
            kept_names: Mutex::default(),
            made: Mutex::default(),
        });
        self.jobs.push(job.clone());
        self.shown = true;
        self.unfolded = None;
        self.send(place, rt, job.clone());
        job
    }

    fn send(&mut self, place: Arc<dyn Place>, rt: &tokio::runtime::Handle, job: Arc<Job>) {
        let key = job.member.clone();
        let (_, tx) = self.workers.entry(key.clone()).or_insert_with(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            rt.spawn(worker(place.clone(), rx, self.touched.clone()));
            (place.clone(), tx)
        });
        if tx.send(job.clone()).is_err() {
            // The worker ended (it cannot, but be sure): a new one.
            self.workers.remove(&key);
            self.send(place, rt, job);
        }
    }

    /// Tries a failed or canceled transfer again, carrying on from what
    /// it had done.
    pub fn retry(&mut self, rt: &tokio::runtime::Handle, id: u64) {
        let Some(job) = self.jobs.iter().find(|j| j.id == id).cloned() else {
            return;
        };
        let Some((place, _)) = self.workers.get(&job.member) else {
            return;
        };
        let place = place.clone();
        job.cancel.store(false, Ordering::Relaxed);
        job.set(&*place, |p| {
            p.phase = Phase::Waiting;
            p.notes.clear();
            p.took = None;
            p.moving_since = None;
        });
        self.send(place, rt, job);
    }

    /// Takes the transfers that are over off the list.
    pub fn clear_finished(&mut self) {
        self.jobs.retain(|j| !j.finished());
    }

    /// A transfer waiting on the person's answer about a name.
    pub fn asking(&self) -> Option<Arc<Job>> {
        self.jobs
            .iter()
            .find(|j| j.clash.locked().is_some())
            .cloned()
    }

    /// How many transfers are not over yet.
    pub fn running(&self) -> usize {
        self.jobs.iter().filter(|j| !j.finished()).count()
    }

    /// Whether the strip shows its rows: as the person chose, else while
    /// anything moves or failed.
    pub fn is_unfolded(&self) -> bool {
        self.unfolded.unwrap_or_else(|| {
            self.jobs
                .iter()
                .any(|j| !j.finished() || matches!(j.progress().phase, Phase::Failed { .. }))
        })
    }
}

/// One computer's worker: its transfers, one at a time.
async fn worker(
    env: Arc<dyn Place>,
    mut rx: mpsc::UnboundedReceiver<Arc<Job>>,
    touched: Arc<Mutex<Vec<(String, String)>>>,
) {
    let env = &*env;
    let member = env.member().to_owned();
    let mut conn: Option<Arc<Files>> = None;
    loop {
        let job = if conn.is_some() {
            tokio::select! {
                job = rx.recv() => job,
                // A minute with nothing to do: let the connection go.
                _ = tokio::time::sleep(Duration::from_secs(60)) => {
                    if let Some(c) = conn.take() { c.close().await; }
                    continue;
                }
            }
        } else {
            rx.recv().await
        };
        let Some(job) = job else { return };
        if job.canceled() {
            job.set(env, |p| p.phase = Phase::Canceled);
            continue;
        }
        let ended = run(env, &member, &job, &mut conn, &touched).await;
        let took = job
            .progress()
            .moving_since
            .map_or(Duration::ZERO, |t| t.elapsed());
        if let Phase::Done = ended {
            let p = job.progress();
            tracing::info!(
                "{} {} of {} ({} files) {} {member} in {:.1} s: {:.1} MB/s",
                match job.way {
                    Way::Down(_) => "downloaded",
                    Way::Up(_) => "uploaded",
                },
                job.title,
                size_words(p.bytes),
                p.files,
                match job.way {
                    Way::Down(_) => "from",
                    Way::Up(_) => "to",
                },
                took.as_secs_f64(),
                p.bytes as f64 / took.as_secs_f64().max(0.001) / 1e6,
            );
        }
        job.set(env, |p| {
            p.phase = ended;
            p.took = Some(took);
            p.current_path = None;
        });
        if let Way::Up(dir) = &job.way {
            touched.locked().push((member.clone(), dir.clone()));
            env.changed();
        }
    }
}

/// How one try ended.
enum Stop {
    Canceled,
    /// The connection went: reconnect and carry on.
    Lost(String),
    Failed(String, String),
}

/// Runs a transfer to its end, reconnecting as often as it takes.
async fn run(
    env: &dyn Place,
    member: &str,
    job: &Arc<Job>,
    conn: &mut Option<Arc<Files>>,
    touched: &Arc<Mutex<Vec<(String, String)>>>,
) -> Phase {
    let mut tries = 0u32;
    let mut since: Option<String> = None;
    loop {
        if job.canceled() {
            return Phase::Canceled;
        }
        // A computer this device's roster took out gets no more of a
        // transfer: the connection is closed and a new one refused.
        if let Some(f) = conn.as_ref()
            && !place::still_here(env, f.host())
        {
            f.close().await;
            *conn = None;
        }
        let files = match conn {
            Some(f) if !f.is_closed() => f.clone(),
            _ => {
                job.set(env, |p| {
                    if p.phase == Phase::Waiting {
                        p.phase = Phase::Preparing;
                    }
                });
                match place::open_files(env).await {
                    Ok(f) => {
                        let f = Arc::new(f);
                        *conn = Some(f.clone());
                        f
                    }
                    Err((ending, transient)) if transient && since.is_some() => {
                        let why = if ending.port_closed {
                            format!("Nothing answers on {member}'s SSH port yet.")
                        } else {
                            ending.title
                        };
                        if !wait(env, job, &mut tries, &mut since, why).await {
                            return Phase::Canceled;
                        }
                        continue;
                    }
                    Err((ending, _)) => {
                        return Phase::Failed {
                            title: ending.title,
                            detail: ending.detail,
                        };
                    }
                }
            }
        };
        let tried = match &job.way {
            Way::Down(to) => download(env, &files, job, to).await,
            Way::Up(to) => upload(env, &files, job, to, touched).await,
        };
        match tried {
            Ok(()) => return Phase::Done,
            Err(Stop::Canceled) => return Phase::Canceled,
            Err(Stop::Failed(title, detail)) => return Phase::Failed { title, detail },
            Err(Stop::Lost(why)) => {
                *conn = None;
                if !wait(env, job, &mut tries, &mut since, why).await {
                    return Phase::Canceled;
                }
            }
        }
    }
}

/// Says the transfer is reconnecting and waits before the next try; false
/// when it was canceled meanwhile.
async fn wait(
    env: &dyn Place,
    job: &Job,
    tries: &mut u32,
    since: &mut Option<String>,
    why: String,
) -> bool {
    let since = since.get_or_insert_with(words::now).clone();
    job.set(env, |p| {
        p.phase = Phase::Reconnecting {
            since,
            why: words::sentence(&why),
        };
        p.rate = 0.0;
    });
    let pause = sftp::backoff(*tries);
    *tries += 1;
    tokio::select! {
        _ = tokio::time::sleep(pause) => {}
        _ = job.wake.notified() => {}
    }
    !job.canceled()
}

/// A file to send: where it comes from, the plan's folder it goes in
/// (`None` for one chosen itself) and its name there, and its size and
/// modified time.
struct Piece {
    from: String,
    dir: Option<usize>,
    name: String,
    size: u64,
    modified: Option<u64>,
}

/// A folder to make: the plan's folder it is in (`None` for one chosen
/// itself), its name there, and its modified time, where known. Each
/// folder's place is kept once, as its parent and its own name, so what a
/// plan holds grows with how many names it has and not with how deep
/// they are.
struct Dir {
    parent: Option<usize>,
    name: String,
    modified: Option<u64>,
}

/// What a transfer will do, read before anything moves.
#[derive(Default)]
struct Plan {
    /// Folders to make, each before what it holds.
    dirs: Vec<Dir>,
    files: Vec<Piece>,
    /// Links inside a chosen folder, left out.
    links: usize,
    /// Names that cannot be names where they are going, left out.
    odd: usize,
    /// Devices, sockets and pipes, left out.
    other: usize,
}

impl Plan {
    fn full(&self) -> bool {
        self.files.len() + self.dirs.len() >= PLAN_MAX
    }

    /// The place of `name` in the plan's folder `dir`, one name per level
    /// under the folder it goes to.
    fn place(&self, mut dir: Option<usize>, name: &str) -> Vec<String> {
        let mut out = vec![name.to_owned()];
        while let Some(at) = dir {
            out.push(self.dirs[at].name.clone());
            dir = self.dirs[at].parent;
        }
        out.reverse();
        out
    }

    fn file_place(&self, f: &Piece) -> Vec<String> {
        self.place(f.dir, &f.name)
    }

    fn dir_place(&self, d: &Dir) -> Vec<String> {
        self.place(d.parent, &d.name)
    }

    /// The chosen name that `name` in the plan's folder `dir` is under.
    fn top<'a>(&'a self, mut dir: Option<usize>, mut name: &'a str) -> &'a str {
        while let Some(at) = dir {
            name = &self.dirs[at].name;
            dir = self.dirs[at].parent;
        }
        name
    }

    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        // "A link … was", or "3 links … were".
        let n = |k: usize, one: &str, many: &str| {
            if k == 1 {
                (one.to_owned(), "was")
            } else {
                (format!("{k} {many}"), "were")
            }
        };
        if self.links > 0 {
            let (what, was) = n(self.links, "A link", "links");
            notes.push(format!(
                "{what} inside the folder {was} left out: links aren't followed."
            ));
        }
        if self.odd > 0 {
            let (what, was) = n(self.odd, "A name", "names");
            notes.push(format!(
                "{what} that can't be a name where it was going {was} left out."
            ));
        }
        if self.other > 0 {
            let (what, was) = n(self.other, "One special file", "special files");
            notes.push(format!("{what} (a device, socket or pipe) {was} left out."));
        }
        notes
    }
}

fn lost_or(e: FileError, doing: &str, member: &str) -> Stop {
    match e {
        FileError::Lost(why) => Stop::Lost(why),
        FileError::Canceled => Stop::Canceled,
        e => {
            let (t, d) = words::file_error(&e, doing, member);
            Stop::Failed(t, d)
        }
    }
}

/// Reads what a download takes: each chosen file, and each chosen
/// folder's files and folders, links inside it left out.
async fn plan_download(files: &Files, job: &Job) -> Result<Plan, Stop> {
    let mut plan = Plan::default();
    let member = &job.member;
    // What the plan holds ([`kept`]): each name and its path on the
    // computer, and each folder still to read.
    let mut held = 0usize;
    for source in &job.sources {
        let name = sftp::file_name(source).to_owned();
        let doing = format!("read {}", sftp::shown_name(&name));
        // Chosen by the person: a link is what it points to.
        let meta = files
            .stat(source)
            .await
            .map_err(|e| lost_or(e, &doing, member))?;
        if local::name(&name).is_none() {
            plan.odd += 1;
            continue;
        }
        match meta.kind {
            Kind::File => plan.files.push(Piece {
                from: source.clone(),
                dir: None,
                name,
                size: meta.size,
                modified: meta.modified,
            }),
            Kind::Folder => {
                plan.dirs.push(Dir {
                    parent: None,
                    name,
                    modified: meta.modified,
                });
                // Each folder still to read: where it is on the computer,
                // which of the plan's it is, and how deep (the chosen
                // folder is the first level).
                let mut stack = vec![(source.clone(), plan.dirs.len() - 1, 1)];
                while let Some((dir, at, depth)) = stack.pop() {
                    let mut inside = Vec::new();
                    files
                        .list(&dir, &mut |piece| inside.extend(piece))
                        .await
                        .map_err(|e| lost_or(e, &doing, member))?;
                    for e in inside {
                        if plan.full() {
                            return Err(too_many());
                        }
                        if local::name(&e.name).is_none() {
                            plan.odd += 1;
                            continue;
                        }
                        let path = sftp::join(&dir, &e.name);
                        let strings = [e.name.len(), path.len()];
                        held += match e.meta.kind {
                            // In `dirs`, and on `stack` until it is read.
                            Kind::Folder => kept(
                                size_of::<Dir>() + size_of::<(String, usize, usize)>(),
                                &strings,
                            ),
                            Kind::File => kept(size_of::<Piece>(), &strings),
                            Kind::Link | Kind::Other => 0,
                        };
                        if held > PLAN_BYTES {
                            return Err(too_long());
                        }
                        match e.meta.kind {
                            Kind::Folder => {
                                if depth >= sftp::DEPTH_MAX {
                                    return Err(too_deep());
                                }
                                plan.dirs.push(Dir {
                                    parent: Some(at),
                                    name: e.name,
                                    modified: e.meta.modified,
                                });
                                stack.push((path, plan.dirs.len() - 1, depth + 1));
                            }
                            Kind::File => plan.files.push(Piece {
                                from: path,
                                dir: Some(at),
                                name: e.name,
                                size: e.meta.size,
                                modified: e.meta.modified,
                            }),
                            Kind::Link => plan.links += 1,
                            Kind::Other => plan.other += 1,
                        }
                    }
                }
            }
            Kind::Link | Kind::Other => plan.other += 1,
        }
    }
    Ok(plan)
}

/// What a transfer of more than [`PLAN_MAX`] files and folders is told.
const TOO_MANY: [&str; 2] = [
    "Too many files",
    "That holds more than a million files and folders. Choose fewer at once.",
];
const _: () = assert!(PLAN_MAX == 1_000_000, "TOO_MANY names the limit in words");

fn too_many() -> Stop {
    Stop::Failed(TOO_MANY[0].into(), TOO_MANY[1].into())
}

fn too_deep() -> Stop {
    Stop::Failed("Too deep to download".into(), sftp::TOO_DEEP.into())
}

fn too_long() -> Stop {
    Stop::Failed(TOO_MANY[0].into(), sftp::TOO_LONG.into())
}

/// The first name of each clash, by its top-level name: the place where
/// it lands is decided once for everything under it.
#[derive(Default)]
struct Clashes {
    /// Top-level names whose place is taken, and whether by the other
    /// kind (a folder where a file goes).
    top: Vec<(String, bool)>,
    /// Files inside a folder that merges into one already there, each
    /// place's names joined by `/`.
    inner: HashSet<String>,
}

impl Clashes {
    fn count(&self) -> usize {
        self.top.len() + self.inner.len()
    }
}

/// Asks the person what to do about `name`, unless they already said for
/// every clash or for this one. `None` when the transfer was canceled.
async fn decide(
    env: &dyn Place,
    job: &Job,
    key: &str,
    clash: Clash,
    all: &mut Option<Choice>,
) -> Option<Choice> {
    if let Some(c) = job.decided.locked().get(key) {
        return Some(*c);
    }
    let chosen = match *all {
        Some(Choice::Replace) if clash.mismatch => Choice::KeepBoth,
        Some(c) => c,
        None => {
            let previous = job.progress().phase;
            job.set(env, |p| p.phase = Phase::Asking);
            *job.answer.locked() = None;
            *job.clash.locked() = Some(clash);
            env.changed();
            let answered = loop {
                if job.canceled() {
                    *job.clash.locked() = None;
                    return None;
                }
                if let Some(a) = job.answer.locked().take() {
                    break a;
                }
                job.wake.notified().await;
            };
            job.set(env, |p| p.phase = previous);
            if answered.1 {
                *all = Some(answered.0);
            }
            answered.0
        }
    };
    job.decided.locked().insert(key.to_owned(), chosen);
    Some(chosen)
}

/// The name Keep Both chose for `key` in this transfer, chosen by `make`
/// the first time.
fn kept_name(job: &Job, key: &str, make: impl FnOnce() -> String) -> String {
    job.kept_names
        .locked()
        .entry(key.to_owned())
        .or_insert_with(make)
        .clone()
}

/// What a file's progress callback does: counts, smooths the rate, says
/// so a few times a second, and stops when canceled.
struct Meter {
    base: u64,
    last: Instant,
    last_bytes: u64,
}

impl Meter {
    fn tick(&mut self, env: &dyn Place, job: &Job, done: u64) -> bool {
        if job.canceled() {
            return false;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last).as_secs_f64();
        if dt >= 0.25 {
            let bytes = self.base + done;
            let inst = bytes.saturating_sub(self.last_bytes) as f64 / dt;
            job.set(env, |p| {
                p.bytes = bytes;
                p.rate = if p.rate == 0.0 {
                    inst
                } else {
                    p.rate * 0.6 + inst * 0.4
                };
            });
            self.last = now;
            self.last_bytes = bytes;
        }
        true
    }
}

async fn download(env: &dyn Place, files: &Files, job: &Arc<Job>, to: &Path) -> Result<(), Stop> {
    let member = job.member.clone();
    let place = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| to.display().to_string());
    match std::fs::metadata(to) {
        Ok(m) if m.is_dir() => {}
        _ => {
            return Err(Stop::Failed(
                format!("Couldn't download {}", job.title),
                format!(
                    "{} isn't a folder on this device. Choose another with Download To.",
                    to.display()
                ),
            ));
        }
    }
    job.set(env, |p| p.phase = Phase::Preparing);
    let plan = plan_download(files, job).await?;

    // Where each top-level name lands, and which names are taken.
    let mut clashes = Clashes::default();
    let tops: Vec<String> = job
        .sources
        .iter()
        .map(|s| sftp::file_name(s).to_owned())
        .collect();
    for (name, src_folder) in tops.iter().map(|n| {
        let folder = plan.dirs.iter().any(|d| d.parent.is_none() && &d.name == n);
        (n, folder)
    }) {
        let Some(target) = local::inside(to, &[name]) else {
            continue;
        };
        if let Ok(meta) = std::fs::symlink_metadata(&target) {
            let here_folder = meta.is_dir() && !meta.file_type().is_symlink();
            if src_folder && here_folder {
                // Merged: the files inside that are already there clash.
                for f in plan
                    .files
                    .iter()
                    .filter(|f| plan.top(f.dir, &f.name) == name)
                {
                    if job.finished.locked().contains(&f.from) {
                        continue;
                    }
                    let rel = plan.file_place(f);
                    let parts: Vec<&str> = rel.iter().map(String::as_str).collect();
                    if local::inside(to, &parts).is_some_and(|p| local::exists(&p)) {
                        clashes.inner.insert(rel.join("/"));
                    }
                }
            } else if !plan.files.iter().any(|f| {
                f.dir.is_none() && &f.name == name && job.finished.locked().contains(&f.from)
            }) {
                clashes.top.push((name.clone(), src_folder != here_folder));
            }
        }
    }
    let count = clashes.count();
    let mut all = None;
    // Top-level names renamed (Keep Both) or skipped.
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut skipped: HashSet<String> = HashSet::new();
    for (name, mismatch) in &clashes.top {
        let clash = Clash {
            name: sftp::shown_name(name),
            place: place.clone(),
            mismatch: *mismatch,
            count,
        };
        match decide(env, job, name, clash, &mut all).await {
            None => return Err(Stop::Canceled),
            Some(Choice::Skip) => {
                skipped.insert(name.clone());
            }
            Some(Choice::KeepBoth) => {
                let free = kept_name(job, name, || {
                    let target = local::inside(to, &[name]).expect("checked");
                    let free = local::keep_both(&target);
                    free.file_name().unwrap().to_string_lossy().into_owned()
                });
                renamed.insert(name.clone(), free);
            }
            Some(Choice::Replace) => {}
        }
    }
    let mut inner: Vec<_> = clashes.inner.iter().cloned().collect();
    inner.sort();
    for rel in inner {
        let rel: Vec<String> = rel.split('/').map(str::to_owned).collect();
        let clash = Clash {
            name: sftp::shown_name(rel.last().unwrap()),
            place: sftp::shown_name(&rel[..rel.len() - 1].join("/")),
            mismatch: false,
            count,
        };
        match decide(env, job, &rel.join("/"), clash, &mut all).await {
            None => return Err(Stop::Canceled),
            Some(Choice::Skip) => {
                skipped.insert(rel.join("/"));
            }
            Some(Choice::KeepBoth) => {
                let free = kept_name(job, &rel.join("/"), || {
                    let parts: Vec<&str> = rel.iter().map(String::as_str).collect();
                    let target = local::inside(to, &parts).expect("checked");
                    let free = local::keep_both(&target);
                    free.file_name().unwrap().to_string_lossy().into_owned()
                });
                renamed.insert(rel.join("/"), free);
            }
            Some(Choice::Replace) => {}
        }
    }
    // A name's place: its top-level name may have been renamed, and the
    // file itself (inside a merged folder).
    let place_of = |rel: &[String]| -> Vec<String> {
        let mut out = rel.to_vec();
        if let Some(n) = renamed.get(&rel[0]) {
            out[0] = n.clone();
        }
        if rel.len() > 1
            && let Some(n) = renamed.get(&rel.join("/"))
        {
            *out.last_mut().unwrap() = n.clone();
        }
        out
    };
    let left_out = |rel: &[String]| skipped.contains(&rel[0]) || skipped.contains(&rel.join("/"));

    // Nothing is left out unless the person skipped something.
    let left_out_file = |f: &Piece| !skipped.is_empty() && left_out(&plan.file_place(f));
    let left_out_dir = |d: &Dir| !skipped.is_empty() && left_out(&plan.dir_place(d));

    let todo: Vec<&Piece> = plan
        .files
        .iter()
        .filter(|f| !left_out_file(f) && !job.finished.locked().contains(&f.from))
        .collect();
    let done_before: u64 = plan
        .files
        .iter()
        .filter(|f| job.finished.locked().contains(&f.from))
        .map(|f| f.size)
        .sum();
    let total = todo.iter().map(|f| f.size).sum::<u64>() + done_before;
    let files_done =
        plan.files.len() - todo.len() - plan.files.iter().filter(|f| left_out_file(f)).count();
    job.set(env, |p| {
        p.phase = Phase::Moving;
        p.moving_since.get_or_insert_with(Instant::now);
        p.total = total;
        p.bytes = done_before;
        p.files_total = todo.len() + files_done;
        p.files = files_done;
        let mut notes = plan.notes();
        notes.retain(|n| !p.notes.contains(n));
        p.notes.extend(notes);
    });
    for dir in &plan.dirs {
        if left_out_dir(dir) {
            continue;
        }
        let landed = place_of(&plan.dir_place(dir));
        let parts: Vec<&str> = landed.iter().map(String::as_str).collect();
        let new = local::inside(to, &parts).is_some_and(|p| !local::exists(&p));
        local::make_dirs(to, &parts).map_err(|e| {
            Stop::Failed(
                format!(
                    "Couldn't make the folder {}",
                    sftp::shown_name(parts.last().unwrap())
                ),
                format!("On this device: {}", words::sentence(&e.to_string())),
            )
        })?;
        if new {
            job.made.locked().insert(landed.join("/"));
        }
    }
    let mut base = done_before;
    for f in todo {
        let parts = place_of(&plan.file_place(f));
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let Some(target) = local::inside(to, &parts) else {
            continue;
        };
        if job.progress().saved.is_none() || f.dir.is_none() {
            let top = local::inside(to, &parts[..1]);
            job.set(env, |p| {
                if p.saved.is_none() {
                    p.saved = top;
                }
            });
        }
        let shown = sftp::shown_name(&f.name);
        job.set(env, |p| {
            p.current = shown.clone();
            p.current_path = Some(f.from.clone());
        });
        // Carry on from a partial file only when it is this transfer's,
        // and the file has not changed since.
        let now = (f.size, f.modified);
        let resume = {
            let mut seen = job.seen.locked();
            let before = seen.insert(f.from.clone(), now);
            match before {
                Some(b) if b == now => true,
                Some(_) => {
                    drop(seen);
                    job.set(env, |p| {
                        p.notes.push(format!(
                            "{shown} changed on {} during the transfer: it was downloaded again from its start.",
                            job.member
                        ))
                    });
                    false
                }
                None => false,
            }
        };
        let doing = format!("download {shown}");
        let (file, have) = local::open_part(&target, resume)
            .map_err(|e| lost_or(FileError::Local(e.to_string()), &doing, &member))?;
        let have = have.min(f.size);
        let mut file = tokio::fs::File::from_std(file);
        let mut meter = Meter {
            base,
            last: Instant::now(),
            last_bytes: base + have,
        };
        let got = files
            .download(&f.from, &mut file, have, f.size, &mut |done| {
                meter.tick(env, job, done)
            })
            .await;
        drop(file);
        if let Err(e) = got {
            if matches!(e, FileError::Canceled) {
                let _ = std::fs::remove_file(local::part(&target));
            }
            return Err(lost_or(e, &doing, &member));
        }
        // Changed while it was read: said, not hidden. A small file is
        // read in a few requests, so only a large one is asked again.
        if f.size >= 1 << 20
            && let Ok(m) = files.stat(&f.from).await
            && (m.size, m.modified) != (f.size, f.modified)
        {
            job.set(env, |p| {
                p.notes.push(format!(
                    "{shown} changed on {member} while it downloaded: the copy may mix old and \
                     new. Download it again once nothing writes to it."
                ))
            });
        }
        // Marked before it has its real name, so it is never there to open
        // without the system's warning.
        if let Err(e) = crate::mark::from_another_computer(&local::part(&target)) {
            tracing::debug!("could not mark a download as from another computer: {e}");
        }
        local::finish(&target)
            .map_err(|e| lost_or(FileError::Local(e.to_string()), &doing, &member))?;
        if let Some(m) = f.modified {
            let _ = times::set_modified(&target, m);
        }
        base += f.size;
        job.finished.locked().insert(f.from.clone());
        job.set(env, |p| {
            p.files += 1;
            p.bytes = base;
        });
    }
    // Last: writing what a folder holds is what changed its time.
    for dir in plan.dirs.iter().filter(|d| !left_out_dir(d)) {
        let landed = place_of(&plan.dir_place(dir));
        if let Some(m) = dir.modified
            && job.made.locked().contains(&landed.join("/"))
        {
            let parts: Vec<&str> = landed.iter().map(String::as_str).collect();
            if let Some(path) = local::inside(to, &parts) {
                let _ = times::set_modified(&path, m);
            }
        }
    }
    Ok(())
}

/// Reads what an upload takes, on this device: each chosen file, and
/// each chosen folder's files and folders, links inside it left out.
fn plan_upload(sources: &[String]) -> Result<Plan, (String, String)> {
    let mut plan = Plan::default();
    for source in sources {
        let path = PathBuf::from(names::to_os(source));
        let Some(name) = path.file_name().map(names::from_os) else {
            plan.odd += 1;
            continue;
        };
        if !sftp::listed_name_ok(&name) {
            plan.odd += 1;
            continue;
        }
        // Chosen by the person: a link is what it points to.
        let meta = std::fs::metadata(&path).map_err(|e| {
            (
                format!("Couldn't read {}", sftp::shown_name(&name)),
                format!("On this device: {}", words::sentence(&e.to_string())),
            )
        })?;
        if meta.is_file() {
            plan.files.push(Piece {
                from: source.clone(),
                dir: None,
                name,
                size: meta.len(),
                modified: mtime(&meta),
            });
            continue;
        }
        if !meta.is_dir() {
            plan.other += 1;
            continue;
        }
        plan.dirs.push(Dir {
            parent: None,
            name,
            modified: mtime(&meta),
        });
        let mut stack = vec![(path, plan.dirs.len() - 1)];
        while let Some((dir, at)) = stack.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|e| {
                (
                    format!("Couldn't read {}", dir.display()),
                    format!("On this device: {}", words::sentence(&e.to_string())),
                )
            })?;
            for entry in entries.flatten() {
                if plan.full() {
                    return Err((TOO_MANY[0].into(), TOO_MANY[1].into()));
                }
                let n = names::from_os(&entry.file_name());
                if !sftp::listed_name_ok(&n) {
                    plan.odd += 1;
                    continue;
                }
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_symlink() {
                    plan.links += 1;
                } else if ft.is_dir() {
                    plan.dirs.push(Dir {
                        parent: Some(at),
                        name: n,
                        modified: entry.metadata().ok().as_ref().and_then(mtime),
                    });
                    stack.push((entry.path(), plan.dirs.len() - 1));
                } else if ft.is_file() {
                    let Ok(m) = entry.metadata() else { continue };
                    plan.files.push(Piece {
                        from: names::from_os(entry.path().as_os_str()),
                        dir: Some(at),
                        name: n,
                        size: m.len(),
                        modified: mtime(&m),
                    });
                } else {
                    plan.other += 1;
                }
            }
        }
    }
    Ok(plan)
}

fn mtime(meta: &std::fs::Metadata) -> Option<u64> {
    meta.modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// The partial name an upload writes on the computer, beside its target.
fn remote_part(dir: &str, name: &str) -> String {
    sftp::join(dir, &format!(".{name}.pace-remote-part"))
}

/// A free name in `dir` on the computer for Keep Both.
async fn remote_keep_both(files: &Files, dir: &str, name: &str) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(at) if at > 0 => (&name[..at], &name[at..]),
        _ => (name, ""),
    };
    for n in 2..10_000 {
        let candidate = format!("{stem} ({n}){ext}");
        if matches!(
            files.lstat(&sftp::join(dir, &candidate)).await,
            Err(FileError::NotFound(_))
        ) {
            return candidate;
        }
    }
    format!("{stem} ({}){ext}", std::process::id())
}

async fn upload(
    env: &dyn Place,
    files: &Files,
    job: &Arc<Job>,
    to: &str,
    touched: &Arc<Mutex<Vec<(String, String)>>>,
) -> Result<(), Stop> {
    let member = job.member.clone();
    job.set(env, |p| p.phase = Phase::Preparing);
    let sources = job.sources.clone();
    let plan = tokio::task::spawn_blocking(move || plan_upload(&sources))
        .await
        .map_err(|e| Stop::Failed("Couldn't read what to upload".into(), e.to_string()))?
        .map_err(|(t, d)| Stop::Failed(t, d))?;
    let doing = format!("upload to {}", sftp::shown_name(to));
    // What is already in the folder it goes to, and in each folder that
    // merges into one already there.
    let mut there: HashMap<String, HashMap<String, Kind>> = HashMap::new();
    let mut names_in = async |dir: &str| -> Result<HashMap<String, Kind>, Stop> {
        if let Some(n) = there.get(dir) {
            return Ok(n.clone());
        }
        let mut names = HashMap::new();
        match files
            .list(dir, &mut |piece| {
                names.extend(piece.into_iter().map(|e| (e.name, e.meta.kind)))
            })
            .await
        {
            Ok(_) | Err(FileError::NotFound(_)) => {}
            Err(e) => return Err(lost_or(e, &doing, &member)),
        }
        there.insert(dir.to_owned(), names.clone());
        Ok(names)
    };
    let here = names_in(to).await?;
    let mut clashes = Clashes::default();
    for source in &job.sources {
        let Some(name) = Path::new(&names::to_os(source))
            .file_name()
            .map(names::from_os)
        else {
            continue;
        };
        let name = name.as_str();
        let src_folder = plan
            .dirs
            .iter()
            .any(|d| d.parent.is_none() && d.name == name);
        let Some(kind) = here.get(name) else { continue };
        let there_folder = *kind == Kind::Folder;
        if src_folder && there_folder {
            for f in plan
                .files
                .iter()
                .filter(|f| plan.top(f.dir, &f.name) == name)
            {
                if job.finished.locked().contains(&f.from) {
                    continue;
                }
                let rel = plan.file_place(f);
                let dir = rel[..rel.len() - 1]
                    .iter()
                    .fold(to.to_owned(), |d, n| sftp::join(&d, n));
                if names_in(&dir).await?.contains_key(&f.name) {
                    clashes.inner.insert(rel.join("/"));
                }
            }
        } else if !plan
            .files
            .iter()
            .any(|f| f.dir.is_none() && f.name == name && job.finished.locked().contains(&f.from))
        {
            clashes
                .top
                .push((name.to_owned(), src_folder != there_folder));
        }
    }
    let count = clashes.count();
    let mut all = None;
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut skipped: HashSet<String> = HashSet::new();
    for (name, mismatch) in &clashes.top {
        let clash = Clash {
            name: sftp::shown_name(name),
            place: sftp::shown_name(to),
            mismatch: *mismatch,
            count,
        };
        match decide(env, job, name, clash, &mut all).await {
            None => return Err(Stop::Canceled),
            Some(Choice::Skip) => {
                skipped.insert(name.clone());
            }
            Some(Choice::KeepBoth) => {
                let known = job.kept_names.locked().get(name.as_str()).cloned();
                let free = match known {
                    Some(n) => n,
                    None => remote_keep_both(files, to, name).await,
                };
                kept_name(job, name, || free.clone());
                renamed.insert(name.clone(), free);
            }
            Some(Choice::Replace) => {}
        }
    }
    let mut inner: Vec<_> = clashes.inner.iter().cloned().collect();
    inner.sort();
    for rel in inner {
        let rel: Vec<String> = rel.split('/').map(str::to_owned).collect();
        let dir = rel[..rel.len() - 1]
            .iter()
            .fold(to.to_owned(), |d, n| sftp::join(&d, n));
        let clash = Clash {
            name: sftp::shown_name(rel.last().unwrap()),
            place: sftp::shown_name(&dir),
            mismatch: false,
            count,
        };
        match decide(env, job, &rel.join("/"), clash, &mut all).await {
            None => return Err(Stop::Canceled),
            Some(Choice::Skip) => {
                skipped.insert(rel.join("/"));
            }
            Some(Choice::KeepBoth) => {
                let key = rel.join("/");
                let known = job.kept_names.locked().get(&key).cloned();
                let free = match known {
                    Some(n) => n,
                    None => remote_keep_both(files, &dir, rel.last().unwrap()).await,
                };
                kept_name(job, &key, || free.clone());
                renamed.insert(key, free);
            }
            Some(Choice::Replace) => {}
        }
    }
    let place_of = |rel: &[String]| -> Vec<String> {
        let mut out = rel.to_vec();
        if let Some(n) = renamed.get(&rel[0]) {
            out[0] = n.clone();
        }
        if rel.len() > 1
            && let Some(n) = renamed.get(&rel.join("/"))
        {
            *out.last_mut().unwrap() = n.clone();
        }
        out
    };
    let left_out = |rel: &[String]| skipped.contains(&rel[0]) || skipped.contains(&rel.join("/"));
    let remote_of = |parts: &[String]| parts.iter().fold(to.to_owned(), |d, n| sftp::join(&d, n));

    let left_out_file = |f: &Piece| !skipped.is_empty() && left_out(&plan.file_place(f));
    let left_out_dir = |d: &Dir| !skipped.is_empty() && left_out(&plan.dir_place(d));

    let finished = |f: &Piece| job.finished.locked().contains(&f.from);
    let todo: Vec<&Piece> = plan
        .files
        .iter()
        .filter(|f| !left_out_file(f) && !finished(f))
        .collect();
    let done_before: u64 = plan
        .files
        .iter()
        .filter(|f| finished(f))
        .map(|f| f.size)
        .sum();
    let files_done = plan.files.iter().filter(|f| finished(f)).count();
    job.set(env, |p| {
        p.phase = Phase::Moving;
        p.moving_since.get_or_insert_with(Instant::now);
        p.total = todo.iter().map(|f| f.size).sum::<u64>() + done_before;
        p.bytes = done_before;
        p.files_total = todo.len() + files_done;
        p.files = files_done;
        let mut notes = plan.notes();
        notes.retain(|n| !p.notes.contains(n));
        p.notes.extend(notes);
    });
    for dir in &plan.dirs {
        if left_out_dir(dir) {
            continue;
        }
        let landed = place_of(&plan.dir_place(dir));
        let path = remote_of(&landed);
        match files.mkdir(&path).await {
            Ok(()) => {
                job.made.locked().insert(landed.join("/"));
            }
            Err(FileError::Exists(_)) | Err(FileError::Failed(_)) => {
                // Already there: as a folder, not a link or a file.
                match files.lstat(&path).await {
                    Ok(m) if m.kind == Kind::Folder => {}
                    Ok(_) => {
                        return Err(Stop::Failed(
                            format!("Couldn't make the folder {}", sftp::shown_name(&path)),
                            format!("Something that isn't a folder has that name on {member}."),
                        ));
                    }
                    Err(e) => {
                        return Err(lost_or(
                            e,
                            &format!("make the folder {}", sftp::shown_name(&path)),
                            &member,
                        ));
                    }
                }
            }
            Err(e) => {
                return Err(lost_or(
                    e,
                    &format!("make the folder {}", sftp::shown_name(&path)),
                    &member,
                ));
            }
        }
    }
    // The folder shown lists again as files land, at most once a second.
    let mut told = Instant::now();
    let mut base = done_before;
    for f in todo {
        let parts = place_of(&plan.file_place(f));
        let target = remote_of(&parts);
        let dir = sftp::parent(&target);
        let name = sftp::file_name(&target).to_owned();
        let part = remote_part(&dir, &name);
        let shown = sftp::shown_name(&name);
        job.set(env, |p| {
            p.current = shown.clone();
            p.current_path = Some(target.clone());
        });
        let doing = format!("upload {shown}");
        let here = names::to_os(&f.from);
        let mut file = match tokio::fs::File::open(&here).await {
            Ok(file) => file,
            Err(e) => return Err(lost_or(FileError::Local(e.to_string()), &doing, &member)),
        };
        let now = (f.size, f.modified);
        let resume = {
            let mut seen = job.seen.locked();
            match seen.insert(f.from.clone(), now) {
                Some(b) if b == now => true,
                Some(_) => {
                    drop(seen);
                    job.set(env, |p| {
                        p.notes.push(format!(
                            "{shown} changed on this device during the transfer: it was sent again from its start."
                        ))
                    });
                    false
                }
                None => false,
            }
        };
        let have = if resume {
            match files.lstat(&part).await {
                Ok(m) if m.kind == Kind::File => m.size.min(f.size),
                Ok(_) | Err(FileError::NotFound(_)) => 0,
                Err(e) => return Err(lost_or(e, &doing, &member)),
            }
        } else {
            0
        };
        let mut meter = Meter {
            base,
            last: Instant::now(),
            last_bytes: base + have,
        };
        let sent = files
            .upload(&mut file, &part, have, f.size, &mut |done| {
                meter.tick(env, job, done)
            })
            .await;
        if let Err(e) = sent {
            if matches!(e, FileError::Canceled) {
                let _ = files.remove_file(&part).await;
            }
            return Err(lost_or(e, &doing, &member));
        }
        if let Ok(m) = std::fs::metadata(&here)
            && (m.len(), mtime(&m)) != (f.size, f.modified)
        {
            job.set(env, |p| {
                p.notes.push(format!(
                    "{shown} changed on this device while it uploaded: the copy may mix old and \
                     new. Upload it again once nothing writes to it."
                ))
            });
        }
        // Into place. A host whose rename will not replace: remove first.
        if let Err(e) = files.rename(&part, &target).await {
            if e.lost() {
                return Err(lost_or(e, &doing, &member));
            }
            match files.lstat(&target).await {
                Ok(m) if m.kind == Kind::Folder => {
                    return Err(Stop::Failed(
                        format!("Couldn't upload {shown}"),
                        format!("A folder has that name on {member}."),
                    ));
                }
                Ok(_) => {
                    files
                        .remove_file(&target)
                        .await
                        .map_err(|e| lost_or(e, &doing, &member))?;
                    files
                        .rename(&part, &target)
                        .await
                        .map_err(|e| lost_or(e, &doing, &member))?;
                }
                Err(_) => return Err(lost_or(e, &doing, &member)),
            }
        }
        if let Some(m) = f.modified {
            files.set_modified(&target, m).await;
        }
        base += f.size;
        job.finished.locked().insert(f.from.clone());
        job.set(env, |p| {
            p.files += 1;
            p.bytes = base;
        });
        if f.dir.is_none() && told.elapsed() > Duration::from_secs(1) {
            told = Instant::now();
            touched.locked().push((member.clone(), to.to_owned()));
            env.changed();
        }
    }
    // Last: writing what a folder holds is what changed its time.
    for dir in plan.dirs.iter().filter(|d| !left_out_dir(d)) {
        let landed = place_of(&plan.dir_place(dir));
        let made = job.made.locked().contains(&landed.join("/"));
        if made && let Some(m) = dir.modified {
            files.set_modified(&remote_of(&landed), m).await;
        }
    }
    Ok(())
}
