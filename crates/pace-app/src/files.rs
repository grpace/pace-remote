//! A computer's files in the drawer (brand/README.md, "Terminal and File
//! List"): a Files tab browses one computer over SFTP on its SSH server,
//! with the same device key and the same check of the host's key as a
//! terminal tab (`pace_ssh::files`).
//!
//! Everything that waits on the network runs on the background runtime:
//! the drawer sends a tab's session an [`Ask`] and draws whatever the
//! session last wrote into [`Shared`], which it locks only to read or to
//! write what arrived, never across a request. A folder lists in pieces,
//! so a large one shows as it is read.
//!
//! A tab whose connection drops reconnects by itself, as a terminal tab
//! does, and lists its folder again; what it showed stays meanwhile.
//! Transfers run apart from browsing, on a connection of their own
//! (`crate::transfers`).

use crate::{
    ops::Env,
    shell::{self, Ending, State},
};
use eframe::egui;
use pace_network::lock::Locked;
use pace_ssh::files::{self as sftp, Entry, FileError, Files, Kind, Meta};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc};

/// The most a text file's Quick Look reads.
pub const PEEK_TEXT: usize = 64_000;
/// The largest image Quick Look opens, in bytes, and in pixels a side.
pub const PEEK_IMAGE: u64 = 20_000_000;
const PEEK_SIDE: u32 = 8192;

/// What the drawer asks a Files tab's session to do.
pub enum Ask {
    /// List a folder: the one shown from now on.
    List(String),
    Mkdir(String),
    Rename {
        from: String,
        to: String,
    },
    /// Count what is inside, for the delete dialog.
    Count(Vec<String>),
    /// Delete these, a folder with all it holds; a link as a link.
    Delete(Vec<String>),
    /// Quick Look at a file.
    Peek(String),
    /// The folders in a folder, for the path field's completion.
    Complete(String),
    /// Reconnect Now.
    Retry,
    /// The tab closed.
    Close,
}

/// One thing in the folder shown, ready to draw and sort.
#[derive(Clone, Debug)]
pub struct Item {
    /// Its name as the host has it.
    pub name: String,
    /// Its name as drawn ([`sftp::shown_name`]).
    pub shown: String,
    /// The name in lower case, for sorting and the filter.
    pub key: String,
    pub meta: Meta,
    /// Its name holds something shown as an escape.
    pub odd: bool,
    /// For a link, what it points to once asked: `None` until then, or
    /// when it points to nothing.
    pub target: Option<Kind>,
    /// A link that was asked about and points to nothing.
    pub broken: bool,
    /// The computer's system hides it, as Windows does for a profile's
    /// junctions and `NTUSER.DAT`.
    pub system_hidden: bool,
}

impl Item {
    fn of(e: Entry) -> Self {
        Self {
            shown: sftp::shown_name(&e.name),
            key: e.name.to_lowercase(),
            odd: sftp::name_is_odd(&e.name),
            system_hidden: e.system_hidden,
            name: e.name,
            meta: e.meta,
            target: None,
            broken: false,
        }
    }

    pub fn hidden(&self) -> bool {
        self.system_hidden || self.name.starts_with('.')
    }
}

/// The folder shown, as far as it has been read.
#[derive(Default)]
pub struct Folder {
    pub path: String,
    pub items: Vec<Item>,
    /// Read to its end.
    pub done: bool,
    pub error: Option<FileError>,
    /// Names left out: ones no folder can hold.
    pub dropped: usize,
    /// Cut short at the most one folder lists.
    pub truncated: bool,
    /// Counts every change, so the drawer knows to sort again.
    pub changed: u64,
}

/// What a count before a delete found.
#[derive(Clone, Debug)]
pub enum Counted {
    Counting,
    /// Files and links, folders, and whether it stopped at
    /// [`sftp::COUNT_MAX`].
    Got {
        files: usize,
        folders: usize,
        more: bool,
    },
    Failed(String),
}

/// What Quick Look shows.
#[derive(Clone)]
pub enum Peek {
    Loading,
    /// The start of a text file, safe to draw; `cut` when there is more.
    Text {
        text: String,
        cut: bool,
    },
    Image {
        image: Arc<egui::ColorImage>,
        width: u32,
        height: u32,
    },
    /// Not text, or not an image this app opens.
    Nothing(String),
    Failed(String, String),
}

/// What a Files tab's session writes, for the drawer to draw.
pub struct Shared {
    pub state: State,
    /// The host user's home, once connected.
    pub home: Option<String>,
    pub folder: Folder,
    /// An edit that failed: a title and what to do, until dismissed.
    pub problem: Option<(String, String)>,
    pub count: Option<Counted>,
    /// A delete under way: how many removed, of how many.
    pub deleting: Option<(usize, usize)>,
    pub peek: Option<(String, Peek)>,
    /// A folder's folders, for the path field.
    pub complete: Option<(String, Vec<String>)>,
}

/// Where a tab starts.
#[derive(Clone, Debug)]
pub enum Start {
    Home,
    Path(String),
    /// Where a kept shell is: Files Here on a terminal tab.
    KeptShell(String),
}

/// One Files tab's connection and what it last heard.
pub struct Browse {
    pub member: String,
    /// The computer as people named it, for every word of its tab.
    pub shown: String,
    pub port: u16,
    pub shared: Arc<Mutex<Shared>>,
    input: mpsc::UnboundedSender<Ask>,
}

impl Browse {
    pub fn start(
        env: &Env,
        rt: &tokio::runtime::Runtime,
        member: &str,
        port: u16,
        at: Start,
    ) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            state: State::Connecting,
            home: None,
            folder: Folder::default(),
            problem: None,
            count: None,
            deleting: None,
            peek: None,
            complete: None,
        }));
        let (tx, rx) = mpsc::unbounded_channel();
        rt.spawn(run(
            Task {
                env: env.clone(),
                member: member.to_owned(),
                port,
                shared: shared.clone(),
            },
            at,
            rx,
        ));
        Self {
            member: member.to_owned(),
            shown: member.to_owned(),
            port,
            shared,
            input: tx,
        }
    }

    pub fn ask(&self, ask: Ask) {
        let _ = self.input.send(ask);
    }

    pub fn state(&self) -> State {
        self.shared.locked().state.clone()
    }

    /// The folder shown, or asked for.
    pub fn path(&self) -> String {
        self.shared.locked().folder.path.clone()
    }
}

impl Drop for Browse {
    fn drop(&mut self) {
        let _ = self.input.send(Ask::Close);
    }
}

struct Task {
    env: Env,
    member: String,
    port: u16,
    shared: Arc<Mutex<Shared>>,
}

impl Task {
    fn write(&self, f: impl FnOnce(&mut Shared)) {
        f(&mut self.shared.locked());
        self.env.ctx.request_repaint();
    }
}

/// Reaches `member` and opens SFTP on it. An error says why in the
/// drawer's words, and whether trying again may work.
pub async fn connect(env: &Env, member: &str, port: u16) -> Result<Files, (Ending, bool)> {
    pace_ssh::place::open_files(&*shell::Reach::new(env, member, port)).await
}

/// A request that failed, in words: a title saying what could not be
/// done, and what happened and what to do.
pub fn words(e: &FileError, doing: &str, member: &str) -> (String, String) {
    pace_ssh::words::file_error(e, doing, member)
}

async fn run(task: Task, at: Start, mut rx: mpsc::UnboundedReceiver<Ask>) {
    let mut lost: Option<String> = None;
    let mut tries = 0u32;
    let mut start = Some(at);
    loop {
        let opened = tokio::select! {
            opened = connect(&task.env, &task.member, task.port) => opened,
            _ = closed(&mut rx) => return,
        };
        let why = match opened {
            Ok(files) => {
                tries = 0;
                lost = None;
                let files = Arc::new(files);
                let home = files.home().to_owned();
                // The first time, where the tab was asked to start; after
                // a drop, the folder it showed.
                let path = match start.take() {
                    Some(Start::Path(p)) => p,
                    Some(Start::KeptShell(name)) => {
                        shell_dir(&task, &name).await.unwrap_or(home.clone())
                    }
                    Some(Start::Home) => home.clone(),
                    None => task.shared.locked().folder.path.clone(),
                };
                task.write(|s| {
                    s.state = State::Live;
                    s.home = Some(home);
                });
                match serve(&task, &files, &mut rx, path).await {
                    None => {
                        files.close().await;
                        return;
                    }
                    Some(Ok(why)) => why,
                    Some(Err(ending)) => {
                        if !ended(&task, &mut rx, ending).await {
                            return;
                        }
                        continue;
                    }
                }
            }
            Err((ending, transient)) => {
                if lost.is_none() || !transient {
                    if !ended(&task, &mut rx, ending).await {
                        return;
                    }
                    continue;
                }
                if ending.port_closed {
                    format!("Nothing answers on {}'s SSH port yet.", task.member)
                } else {
                    format!("{}.", ending.title)
                }
            }
        };
        let since = lost.get_or_insert_with(shell::now).clone();
        task.write(|s| {
            s.state = State::Reconnecting(Ending {
                title: format!("Reconnecting to {}…", task.member),
                detail: why,
                failed: false,
                at: since,
                port_closed: false,
                gone: false,
                removed: false,
            })
        });
        let deadline = tokio::time::Instant::now() + sftp::backoff(tries);
        tries += 1;
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => break,
                ask = rx.recv() => match ask {
                    Some(Ask::Retry) => break,
                    Some(Ask::Close) | None => return,
                    // Browsing while away: the folder is listed once back.
                    Some(Ask::List(p)) => task.write(|s| {
                        s.folder = Folder { path: p, changed: s.folder.changed + 1, ..Folder::default() };
                    }),
                    Some(_) => task.write(|s| {
                        s.problem = Some((
                            format!("{} isn't connected", task.member),
                            "The connection dropped and is coming back. Try again once it's back.".into(),
                        ));
                    }),
                },
            }
        }
    }
}

/// The tab ended, as `ending` says: waits for Reconnect (`true`), or the
/// tab to close (`false`).
async fn ended(task: &Task, rx: &mut mpsc::UnboundedReceiver<Ask>, ending: Ending) -> bool {
    task.write(|s| s.state = State::Ended(ending));
    loop {
        match rx.recv().await {
            Some(Ask::Retry) => break,
            Some(Ask::Close) | None => return false,
            Some(Ask::List(p)) => task.write(|s| s.folder.path = p),
            Some(_) => {}
        }
    }
    task.write(|s| s.state = State::Connecting);
    true
}

/// Where the kept shell `name` is, if its host says.
async fn shell_dir(task: &Task, name: &str) -> Option<String> {
    let answer = shell::kept_request(&task.env, &task.member, task.port, "list")
        .await
        .ok()?;
    let reply: pace_ssh::kept::ListReply = serde_json::from_slice(&answer.output).ok()?;
    reply.shells.into_iter().find(|k| k.name == name)?.cwd
}

/// Carries a live connection: each request runs on its own, so a large
/// folder listing does not hold up a rename. `None` when the tab closed;
/// otherwise why the connection ended: a reason to reconnect, or an
/// ending for good (this device's roster took the computer out).
async fn serve(
    task: &Task,
    files: &Arc<Files>,
    rx: &mut mpsc::UnboundedReceiver<Ask>,
    path: String,
) -> Option<Result<String, Ending>> {
    let place = shell::Reach::new(&task.env, &task.member, task.port);
    let lost = Arc::new(Notify::new());
    let ctx = Ctx {
        files: files.clone(),
        shared: task.shared.clone(),
        env: task.env.clone(),
        member: task.member.clone(),
        lost: lost.clone(),
    };
    tokio::spawn(list(ctx.clone(), path));
    let mut watch = tokio::time::interval(Duration::from_secs(2));
    loop {
        tokio::select! {
            ask = rx.recv() => {
                let ctx = ctx.clone();
                match ask {
                    Some(Ask::Close) | None => return None,
                    Some(Ask::Retry) => {}
                    Some(Ask::List(p)) => { tokio::spawn(list(ctx, p)); }
                    Some(Ask::Mkdir(p)) => { tokio::spawn(mkdir(ctx, p)); }
                    Some(Ask::Rename { from, to }) => { tokio::spawn(rename(ctx, from, to)); }
                    Some(Ask::Count(paths)) => { tokio::spawn(count(ctx, paths)); }
                    Some(Ask::Delete(paths)) => { tokio::spawn(delete(ctx, paths)); }
                    Some(Ask::Peek(p)) => { tokio::spawn(peek(ctx, p)); }
                    Some(Ask::Complete(p)) => { tokio::spawn(complete(ctx, p)); }
                }
            }
            _ = lost.notified() => break,
            _ = watch.tick() => {
                if files.is_closed() {
                    break;
                }
                // Taken out of this device's fleet: over now, whether or
                // not the computer has heard.
                if !pace_ssh::place::still_here(&*place, files.host()) {
                    files.close().await;
                    return Some(Err(pace_ssh::place::removed_here(&task.member)));
                }
            }
        }
    }
    files.close().await;
    Some(Ok(match files.host_said() {
        Some(said) => shell::sentence(&pace_protocol::text::shown(&said)),
        None => format!("The connection to {} dropped.", task.member),
    }))
}

/// What a request's task works with.
#[derive(Clone)]
struct Ctx {
    files: Arc<Files>,
    shared: Arc<Mutex<Shared>>,
    env: Env,
    member: String,
    lost: Arc<Notify>,
}

impl Ctx {
    fn write(&self, f: impl FnOnce(&mut Shared)) {
        f(&mut self.shared.locked());
        self.env.ctx.request_repaint();
    }

    /// A request failed: say so, and reconnect when the connection went.
    fn failed(&self, e: &FileError, doing: &str) {
        if e.lost() {
            self.lost.notify_one();
        }
        let (title, detail) = words(e, doing, &self.member);
        self.write(|s| s.problem = Some((title, detail)));
    }

    fn name(path: &str) -> String {
        sftp::shown_name(sftp::file_name(path))
    }
}

async fn list(ctx: Ctx, path: String) {
    let changed = {
        let mut s = ctx.shared.locked();
        // The same folder again (Refresh): what it showed stays until the
        // new listing's first piece.
        let again = s.folder.path == path;
        let changed = s.folder.changed + 1;
        if again {
            s.folder.changed = changed;
            s.folder.done = false;
            s.folder.error = None;
        } else {
            s.folder = Folder {
                path: path.clone(),
                changed,
                ..Folder::default()
            };
        }
        changed
    };
    ctx.env.ctx.request_repaint();
    let began = Instant::now();
    let mut first = true;
    // Each piece is added only while this listing is still the one shown:
    // a newer one (another folder, a refresh) takes over.
    let mine = |s: &Shared, at: u64| s.folder.path == path && s.folder.changed == at;
    let mut at = changed;
    // Pieces are handed over at most every 150 ms (the first at once):
    // each hand-over makes the drawer sort the folder again.
    let mut held: Vec<Item> = Vec::new();
    let mut last = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut stale = false;
    let listed = ctx
        .files
        .list(&path, &mut |piece| {
            if stale {
                return;
            }
            held.extend(piece.into_iter().map(Item::of));
            if last.elapsed() < Duration::from_millis(150) {
                return;
            }
            last = Instant::now();
            let mut s = ctx.shared.locked();
            if !mine(&s, at) {
                stale = true;
                return;
            }
            if first {
                s.folder.items.clear();
                first = false;
            }
            s.folder.items.append(&mut held);
            s.folder.changed += 1;
            at = s.folder.changed;
            drop(s);
            ctx.env.ctx.request_repaint();
        })
        .await;
    let ended = {
        let mut s = ctx.shared.locked();
        if !mine(&s, at) {
            return;
        }
        if first {
            s.folder.items.clear();
        }
        s.folder.items.append(&mut held);
        s.folder.done = true;
        s.folder.changed += 1;
        let links = s.folder.items.iter().any(|i| i.meta.kind == Kind::Link);
        let done_at = s.folder.changed;
        match listed {
            Ok(l) => {
                s.folder.dropped = l.dropped;
                s.folder.truncated = l.truncated;
                tracing::info!(
                    "listed {} of {path} on {} in {:.0} ms",
                    l.entries,
                    ctx.member,
                    began.elapsed().as_secs_f64() * 1000.0
                );
            }
            Err(e) => {
                if e.lost() {
                    ctx.lost.notify_one();
                }
                s.folder.error = Some(e);
            }
        }
        (links, done_at)
    };
    ctx.env.ctx.request_repaint();
    let (links, done_at) = ended;
    if links {
        resolve_links(&ctx, &path, done_at).await;
    }
}

/// The most links in one folder asked where they point.
const LINKS_ASKED: usize = 1000;

/// Asks where each link in the folder points, a few at a time, so a link
/// to a folder opens as one. The link itself stays a link.
async fn resolve_links(ctx: &Ctx, path: &str, at: u64) {
    let names: Vec<String> = {
        let s = ctx.shared.locked();
        s.folder
            .items
            .iter()
            .filter(|i| i.meta.kind == Kind::Link)
            .take(LINKS_ASKED)
            .map(|i| i.name.clone())
            .collect()
    };
    let mut set = tokio::task::JoinSet::new();
    let mut names = names.into_iter();
    let mut found = Vec::new();
    loop {
        while set.len() < 16 {
            let Some(name) = names.next() else { break };
            let (files, full) = (ctx.files.clone(), sftp::join(path, &name));
            set.spawn(async move { (name, files.stat(&full).await) });
        }
        let Some(Ok((name, got))) = set.join_next().await else {
            break;
        };
        found.push((name, got.ok().map(|m| m.kind)));
    }
    if found.is_empty() {
        return;
    }
    {
        let mut s = ctx.shared.locked();
        if s.folder.path != path || s.folder.changed != at {
            return;
        }
        let found: std::collections::HashMap<String, Option<Kind>> = found.into_iter().collect();
        for item in &mut s.folder.items {
            if let Some(target) = found.get(&item.name) {
                item.target = *target;
                item.broken = target.is_none();
            }
        }
        s.folder.changed += 1;
    }
    ctx.env.ctx.request_repaint();
}

/// Lists the folder shown again, after a change to it.
async fn relist(ctx: &Ctx) {
    let path = ctx.shared.locked().folder.path.clone();
    list(ctx.clone(), path).await;
}

async fn mkdir(ctx: Ctx, path: String) {
    if let Err(e) = ctx.files.mkdir(&path).await {
        ctx.failed(&e, &format!("make the folder {}", Ctx::name(&path)));
    }
    relist(&ctx).await;
}

async fn rename(ctx: Ctx, from: String, to: String) {
    // SFTP's rename replaces what is there on some hosts: never let it.
    if ctx.files.lstat(&to).await.is_ok() {
        ctx.failed(
            &FileError::Exists(String::new()),
            &format!("rename {} to {}", Ctx::name(&from), Ctx::name(&to)),
        );
        return;
    }
    if let Err(e) = ctx.files.rename(&from, &to).await {
        ctx.failed(
            &e,
            &format!("rename {} to {}", Ctx::name(&from), Ctx::name(&to)),
        );
    }
    relist(&ctx).await;
}

async fn count(ctx: Ctx, paths: Vec<String>) {
    ctx.write(|s| s.count = Some(Counted::Counting));
    let counted = match ctx.files.walk(&paths, sftp::COUNT_MAX).await {
        Ok((all, more)) => {
            let folders = all.iter().filter(|(_, k)| *k == Kind::Folder).count();
            Counted::Got {
                files: all.len() - folders,
                folders,
                more,
            }
        }
        Err(e) => {
            if e.lost() {
                ctx.lost.notify_one();
            }
            Counted::Failed(words(&e, "count what is inside", &ctx.member).1)
        }
    };
    ctx.write(|s| s.count = Some(counted));
}

async fn delete(ctx: Ctx, paths: Vec<String>) {
    // Only ever everything inside: a list cut short would leave a folder
    // half deleted.
    let walked = match ctx.files.walk(&paths, usize::MAX).await {
        Ok((_, true)) => Err(FileError::Failed(sftp::TOO_LONG.into())),
        walked => walked.map(|(all, _)| all),
    };
    let all = match walked {
        Ok(all) => all,
        Err(e) => {
            ctx.write(|s| s.deleting = None);
            ctx.failed(&e, "delete");
            relist(&ctx).await;
            return;
        }
    };
    let total = all.len();
    ctx.write(|s| s.deleting = Some((0, total)));
    let mut last = Instant::now();
    // What a folder holds goes before the folder: walk() lists a folder
    // before its inside, so backwards.
    for (n, (path, kind)) in all.iter().rev().enumerate() {
        let done = match kind {
            Kind::Folder => ctx.files.remove_dir(path).await,
            _ => ctx.files.remove_file(path).await,
        };
        if let Err(e) = done {
            ctx.write(|s| s.deleting = None);
            ctx.failed(&e, &format!("delete {}", Ctx::name(path)));
            relist(&ctx).await;
            return;
        }
        if last.elapsed() > Duration::from_millis(100) {
            last = Instant::now();
            ctx.write(|s| s.deleting = Some((n + 1, total)));
        }
    }
    ctx.write(|s| s.deleting = None);
    relist(&ctx).await;
}

async fn peek(ctx: Ctx, path: String) {
    ctx.write(|s| s.peek = Some((path.clone(), Peek::Loading)));
    let name = Ctx::name(&path);
    let shown = async {
        let meta = ctx.files.stat(&path).await?;
        if meta.kind == Kind::Folder {
            return Ok::<Peek, FileError>(Peek::Nothing("It's a folder.".into()));
        }
        // A pipe or a device would hold the host's SFTP until it times out.
        if meta.kind == Kind::Other {
            return Ok(Peek::Nothing(
                "It's a special file (a device, socket or pipe), so there's nothing to show."
                    .into(),
            ));
        }
        let head = ctx.files.read_head(&path, PEEK_TEXT).await?;
        if let Some(kind) = image_kind(&head) {
            if meta.size > PEEK_IMAGE {
                return Ok(Peek::Nothing(format!(
                    "It's an image of {}, larger than Quick Look opens ({}). Download it to see it.",
                    size_words(meta.size),
                    size_words(PEEK_IMAGE)
                )));
            }
            let bytes = if meta.size as usize <= head.len() {
                head
            } else {
                ctx.files.read_head(&path, PEEK_IMAGE as usize).await?
            };
            return Ok(tokio::task::spawn_blocking(move || decode(&bytes, kind))
                .await
                .unwrap_or_else(|_| Peek::Nothing("It couldn't be read as an image.".into())));
        }
        if head.contains(&0) {
            return Ok(Peek::Nothing(
                "No preview for this kind of file. Download it to open it.".into(),
            ));
        }
        let cut = meta.size > head.len() as u64;
        Ok(Peek::Text {
            text: shown_text(&String::from_utf8_lossy(&head)),
            cut,
        })
    };
    let peeked = match shown.await {
        Ok(p) => p,
        Err(e) => {
            if e.lost() {
                ctx.lost.notify_one();
            }
            let (t, d) = words(&e, &format!("open {name}"), &ctx.member);
            Peek::Failed(t, d)
        }
    };
    ctx.write(|s| {
        if s.peek.as_ref().is_some_and(|(p, _)| *p == path) {
            s.peek = Some((path, peeked));
        }
    });
}

async fn complete(ctx: Ctx, dir: String) {
    let mut folders = Vec::new();
    let listed = ctx
        .files
        .list(&dir, &mut |piece| {
            folders.extend(
                piece
                    .into_iter()
                    .filter(|e| e.meta.kind == Kind::Folder && !sftp::name_is_odd(&e.name))
                    .map(|e| e.name),
            )
        })
        .await;
    if listed.is_ok() {
        folders.sort_by_key(|n| n.to_lowercase());
        ctx.write(|s| s.complete = Some((dir, folders)));
    }
}

/// Which image a file's first bytes say it is.
fn image_kind(head: &[u8]) -> Option<image::ImageFormat> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(image::ImageFormat::Png)
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(image::ImageFormat::Jpeg)
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        Some(image::ImageFormat::Gif)
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        Some(image::ImageFormat::WebP)
    } else {
        None
    }
}

/// Decodes an image within bounds: its sides and the memory it may take
/// are capped before anything is allocated for it.
fn decode(bytes: &[u8], kind: image::ImageFormat) -> Peek {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), kind);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(PEEK_SIDE);
    limits.max_image_height = Some(PEEK_SIDE);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    match reader.decode() {
        Ok(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            Peek::Image {
                image: Arc::new(egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                )),
                width: w,
                height: h,
            }
        }
        Err(image::ImageError::Limits(_)) => Peek::Nothing(format!(
            "It's larger than Quick Look opens ({PEEK_SIDE} pixels a side). Download it to see it."
        )),
        Err(e) => Peek::Nothing(format!("It couldn't be read as an image: {e}.")),
    }
}

/// A text file's start as it may be drawn: tabs as spaces, and every
/// other control or bidirectional character as an escape, as names are.
pub fn shown_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = line.replace('\t', "    ");
        out.push_str(&sftp::escaped(&line));
        out.push('\n');
    }
    out.pop();
    out
}

/// A size in words: 0 B, 812 B, 14.2 KB, 3.1 GB (powers of 1000, as a
/// file manager shows them).
pub use pace_ssh::words::size_words;

/// Resolves when the tab closes.
async fn closed(rx: &mut mpsc::UnboundedReceiver<Ask>) {
    loop {
        match rx.recv().await {
            Some(Ask::Close) | None => return,
            _ => {}
        }
    }
}
