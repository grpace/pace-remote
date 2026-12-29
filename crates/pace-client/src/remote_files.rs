//! A computer's files, for the phone: its folders over SFTP
//! (`pace_ssh::files`, the desktop's), and downloads and uploads that
//! resume after a drop (`pace_ssh::transfers`, the desktop's engine).
//! What a computer lists is held to what a name can be, and a name saved
//! on the phone is made one plain name inside the folder it is saved in,
//! as on the desktop.

use crate::{
    ClientError, Device, runtime,
    shell::{PhonePlace, ScreenListener},
};
use pace_network::lock::Locked;
use pace_ssh::{
    files::{self as sftp, Entry, FileError, Files, Kind},
    place::{self, Place},
    transfers::{self, Choice, Phase, Transfers, Way},
    words,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Why a request about a computer's files did not happen, in words.
fn said(title: String, detail: String) -> ClientError {
    ClientError::Unavailable { title, detail }
}

/// What a thing in a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    /// A folder.
    Folder,
    /// An ordinary file.
    File,
    /// A symbolic link.
    Link,
    /// Something else: a device, a socket.
    Other,
}

/// One thing in a folder.
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteEntry {
    /// Its name as the computer has it: what every request about it uses.
    pub name: String,
    /// Its name to show: a control or right-to-left character, or a byte
    /// that was not UTF-8, as an escape.
    pub shown: String,
    /// Its full path on the computer.
    pub path: String,
    /// What it is.
    pub kind: FileKind,
    /// In bytes, as the computer says.
    pub size: u64,
    /// Unix seconds, when the computer said.
    pub modified: Option<u64>,
    /// Hidden: its name starts with a dot, or the computer's system hides
    /// it (Windows' Hidden and System attributes).
    pub hidden: bool,
    /// The line under its name: its size or what it is, and when it
    /// changed.
    pub details: String,
}

/// A folder's contents.
#[derive(Debug, Clone, uniffi::Record)]
pub struct RemoteFolder {
    /// The folder's path as the computer resolved it.
    pub path: String,
    /// Folders first, then by name, ignoring case.
    pub entries: Vec<RemoteEntry>,
    /// Names no folder can hold, left out.
    pub dropped: u32,
    /// Cut short: the folder holds more than a list carries.
    pub truncated: bool,
    /// Under the list, when either of those left names out.
    pub note: Option<String>,
}

/// Where a transfer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TransferPhase {
    /// In line behind other transfers.
    Waiting,
    /// Getting ready: what there is to carry is being listed.
    Preparing,
    /// Bytes are moving.
    Moving,
    /// A name is already there: see [`TransferInfo::clash`].
    Asking,
    /// The connection dropped: it goes on by itself when the computer
    /// answers again.
    Reconnecting,
    /// Everything arrived.
    Done,
    /// It stopped on an error: see [`TransferInfo::headline`].
    Failed,
    /// The person stopped it. Its partial file is removed; trying again
    /// sends what did not arrive.
    Canceled,
}

/// A name already where a file is going.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TransferClash {
    /// The name that is already there.
    pub name: String,
    /// Where: "Downloads", "/home/you/site".
    pub place: String,
    /// One is a folder and the other a file: it cannot be replaced.
    pub mismatch: bool,
    /// How many names clash in this transfer, this one included.
    pub count: u32,
}

/// What to do about a name that clashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ClashChoice {
    /// Put the new one in its place.
    Replace,
    /// Keep both, the new one under another name.
    KeepBoth,
    /// Leave what is there, and do not carry this one.
    Skip,
}

/// One download or upload, and how far it has come.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TransferInfo {
    /// Its number, for [`RemoteFiles::transfer`] and the calls that act on
    /// one.
    pub id: u64,
    /// A name, or "3 items".
    pub title: String,
    /// To the phone (true) or to the computer.
    pub download: bool,
    /// Where it is.
    pub phase: TransferPhase,
    /// Bytes carried so far.
    pub bytes: u64,
    /// Bytes in all, once counted.
    pub total: u64,
    /// Files carried so far.
    pub files: u32,
    /// Files in all, once counted.
    pub files_total: u32,
    /// Bytes a second, smoothed.
    pub rate: f64,
    /// The file on its way.
    pub current: String,
    /// What the person should know: links left out, a file that changed
    /// and started over.
    pub notes: Vec<String>,
    /// Where a finished download's first item landed on the phone.
    pub saved: Option<String>,
    /// The name it is asking about, while it is [`TransferPhase::Asking`].
    pub clash: Option<TransferClash>,
    /// The line under its name, as every app says it
    /// (`pace_ssh::transfers::Progress::line`).
    pub line: String,
}

/// What the system's notice of transfers under way says while the app is
/// away (a Live Activity, a notification): its title, and how far they
/// have come together.
#[uniffi::export]
pub fn transfers_notice(moving: Vec<TransferInfo>) -> Vec<String> {
    let title = match moving.as_slice() {
        [] => "Finishing".to_owned(),
        [one] if one.download => format!("Downloading {}", one.title),
        [one] => format!("Uploading {}", one.title),
        all => format!("{} File Transfers", all.len()),
    };
    let (done, total) = moving
        .iter()
        .fold((0, 0), |(d, t), m| (d + m.bytes, t + m.total));
    vec![
        title,
        if total > 0 {
            format!(
                "{} of {}",
                words::size_words(done),
                words::size_words(total)
            )
        } else {
            "Getting ready".into()
        },
    ]
}

/// One computer's files: browsing on a connection of its own, and the
/// transfers on another.
#[derive(uniffi::Object)]
pub struct RemoteFiles {
    place: Arc<PhonePlace>,
    browse: tokio::sync::Mutex<Option<Arc<Files>>>,
    transfers: Mutex<Transfers>,
}

/// A path from a computer as it may be drawn: each control or
/// bidirectional character as an escape (`\u{202E}`), as a name in a list
/// is, so a path can neither turn text around nor hide a character.
#[uniffi::export]
pub fn shown_path(path: String) -> String {
    sftp::escaped(&path)
}

/// What a phone says when a download is saved: on this device, never "in
/// Downloads", which reads as the computer's own folder of that name.
/// `device` is the word for this device ("iPhone", "phone").
#[uniffi::export]
pub fn saved_here_words(name: String, device: String) -> String {
    format!("{} is saved on this {device}", sftp::shown_name(&name))
}

/// A size in words, as every app writes one: "812 B", "64 KB", "1.2 GB".
#[uniffi::export]
pub fn size_words(bytes: u64) -> String {
    words::size_words(bytes)
}

/// A path to copy: as it is, unless it holds a character a terminal or a
/// shell would act on (a line break, an escape) or a byte that is not
/// UTF-8; then quoted as Bash's `$'…'`, so pasting it can never press a
/// key and names the file by its real bytes.
#[uniffi::export]
pub fn path_to_copy(path: &str) -> String {
    if !sftp::name_is_odd(path) {
        return path.to_owned();
    }
    let mut out = String::from("$'");
    for c in path.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            c if pace_protocol::text::is_unsafe(c) && (c as u32) < 0x100 => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if pace_protocol::text::is_unsafe(c) => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => match pace_ssh::names::raw_byte(c) {
                Some(byte) => out.push_str(&format!("\\x{byte:02x}")),
                None => out.push(c),
            },
        }
    }
    out.push('\'');
    out
}

/// A folder as a person reads where it is, the same on every platform:
/// the home folder as "Home" and what is under it after it ("Home ›
/// Documents › Taxes"), as the desktop's path bar names it; a folder
/// elsewhere as its path. Never `~`, which only a shell's user knows.
#[uniffi::export]
pub fn shown_folder(path: String, home: Option<String>) -> String {
    if let Some(home) = home.filter(|h| !h.is_empty() && h != "/") {
        let home = home.trim_end_matches('/');
        let rest = if path.trim_end_matches('/') == home {
            Some("")
        } else {
            path.strip_prefix(home).and_then(|r| r.strip_prefix('/'))
        };
        if let Some(rest) = rest {
            let mut parts = vec!["Home".to_owned()];
            parts.extend(
                rest.split('/')
                    .filter(|s| !s.is_empty())
                    .map(sftp::shown_name),
            );
            return parts.join(" \u{203a} ");
        }
    }
    sftp::escaped(&path)
}

#[uniffi::export]
impl Device {
    /// Opens `member`'s files (a computer of this device's fleet) at
    /// `ssh_port` (0 for the default). Nothing connects until the first
    /// request. `listener` hears every change to the transfers.
    pub fn open_files(
        self: Arc<Self>,
        member: String,
        ssh_port: u16,
        listener: Arc<dyn ScreenListener>,
    ) -> Result<Arc<RemoteFiles>, ClientError> {
        self.opened_now(&member);
        let place = PhonePlace::new(self, &member, ssh_port)?;
        place.listen(listener);
        Ok(Arc::new(RemoteFiles {
            place,
            browse: tokio::sync::Mutex::new(None),
            transfers: Mutex::new(Transfers::default()),
        }))
    }
}

impl RemoteFiles {
    /// Runs `ask` on the browsing connection, connecting first when there
    /// is none; a connection that turns out to be gone is made again
    /// once.
    fn with<T>(
        &self,
        doing: &str,
        ask: impl AsyncFn(&Files) -> Result<T, FileError>,
    ) -> Result<T, ClientError> {
        let member = self.place.member.clone();
        runtime().block_on(async {
            let mut slot = self.browse.lock().await;
            for attempt in 0..2 {
                // A computer this device's roster took out: its connection
                // is closed and none is tried, since a new one could only
                // be refused as a key the fleet doesn't know.
                let gone = match slot.as_ref() {
                    Some(f) => !place::still_here(&*self.place, f.host()),
                    None => self
                        .place
                        .roster_now()
                        .is_some_and(|roster| roster.member(&member).is_none()),
                };
                if gone {
                    if let Some(f) = slot.take() {
                        f.close().await;
                    }
                    let e = place::removed_here(&member);
                    return Err(said(e.title, e.detail));
                }
                let files = match slot.as_ref() {
                    Some(f) if !f.is_closed() => f.clone(),
                    _ => {
                        let f = place::open_files(&*self.place)
                            .await
                            .map_err(|(e, _)| said(e.title, e.detail))?;
                        let f = Arc::new(f);
                        *slot = Some(f.clone());
                        f
                    }
                };
                match ask(&files).await {
                    Ok(v) => return Ok(v),
                    Err(FileError::Lost(_)) if attempt == 0 => {
                        *slot = None;
                    }
                    Err(e) => {
                        if e.lost() {
                            *slot = None;
                        }
                        let (t, d) = words::file_error(&e, doing, &member);
                        return Err(said(t, d));
                    }
                }
            }
            Err(said(
                format!("Couldn't {doing}"),
                format!("The connection to {member} keeps dropping. Try again in a moment."),
            ))
        })
    }

    fn info(job: &transfers::Job) -> TransferInfo {
        let p = job.progress();
        let phase = match &p.phase {
            Phase::Waiting => TransferPhase::Waiting,
            Phase::Preparing => TransferPhase::Preparing,
            Phase::Moving => TransferPhase::Moving,
            Phase::Asking => TransferPhase::Asking,
            Phase::Reconnecting { .. } => TransferPhase::Reconnecting,
            Phase::Done => TransferPhase::Done,
            Phase::Failed { .. } => TransferPhase::Failed,
            Phase::Canceled => TransferPhase::Canceled,
        };
        let line = p.line(&job.way, &job.member);
        TransferInfo {
            id: job.id,
            title: job.title.clone(),
            download: matches!(job.way, Way::Down(_)),
            phase,
            bytes: p.bytes,
            total: p.total,
            files: p.files as u32,
            files_total: p.files_total as u32,
            rate: p.rate,
            current: p.current,
            notes: p.notes,
            saved: p.saved.map(|s| s.to_string_lossy().into_owned()),
            clash: job.clash.locked().clone().map(|c| TransferClash {
                name: c.name,
                place: c.place,
                mismatch: c.mismatch,
                count: c.count as u32,
            }),
            line,
        }
    }

    fn job(&self, id: u64) -> Option<Arc<transfers::Job>> {
        self.transfers
            .locked()
            .jobs
            .iter()
            .find(|j| j.id == id)
            .cloned()
    }
}

fn entry(e: Entry, dir: &str) -> RemoteEntry {
    let mut entry = RemoteEntry {
        shown: sftp::shown_name(&e.name),
        path: sftp::join(dir, &e.name),
        kind: match e.meta.kind {
            Kind::Folder => FileKind::Folder,
            Kind::File => FileKind::File,
            Kind::Link => FileKind::Link,
            Kind::Other => FileKind::Other,
        },
        size: e.meta.size,
        modified: e.meta.modified,
        hidden: e.hidden(),
        name: e.name,
        details: String::new(),
    };
    entry.details = crate::labels::entry_details(&entry);
    entry
}

#[uniffi::export]
impl RemoteFiles {
    /// The computer these files are on, by its name in the fleet.
    pub fn member(&self) -> String {
        self.place.member.clone()
    }

    /// What to say when this device's list no longer has this computer,
    /// or the computer turned this device away (a session of its screen
    /// was refused for it: `net::turned_away`): a Files tab has no
    /// connection to watch while idle, so the app asks now and then, and
    /// ends the tab: the title, a line break and what happened. `None`
    /// while it is still in the fleet and admits this device.
    pub fn removed_words(&self) -> Option<String> {
        let member = &self.place.member;
        if let Some(words) = crate::net::turned_away(member) {
            return Some(words);
        }
        let gone = self
            .place
            .roster_now()
            .is_some_and(|roster| roster.member(member).is_none());
        gone.then(|| {
            let e = place::removed_here(member);
            format!("{}\n{}", e.title, e.detail)
        })
    }

    /// The folder the computer's user starts in. Blocks.
    pub fn home(&self) -> Result<String, ClientError> {
        self.with("open the home folder", async |f| Ok(f.home().to_owned()))
    }

    /// Lists the folder `path`. Blocks.
    pub fn list(&self, path: String) -> Result<RemoteFolder, ClientError> {
        let (resolved, mut entries, listing) = self.with("open this folder", async |f| {
            let resolved = f.realpath(&path).await?;
            let mut all = Vec::new();
            let listing = f.list(&resolved, &mut |piece| all.extend(piece)).await?;
            Ok((resolved, all, listing))
        })?;
        entries.sort_by(|a, b| {
            (a.meta.kind != Kind::Folder, a.name.to_lowercase())
                .cmp(&(b.meta.kind != Kind::Folder, b.name.to_lowercase()))
        });
        Ok(RemoteFolder {
            entries: entries.into_iter().map(|e| entry(e, &resolved)).collect(),
            path: resolved,
            dropped: listing.dropped as u32,
            truncated: listing.truncated,
            note: crate::labels::folder_note(listing.truncated, listing.dropped as u32),
        })
    }

    /// A new folder `name` in `dir`. Blocks.
    pub fn make_folder(&self, dir: String, name: String) -> Result<(), ClientError> {
        let name = name.trim().to_owned();
        if !sftp::listed_name_ok(&name) {
            return Err(said(
                "Couldn't make the folder".into(),
                "A name can't be empty, `.` or `..`, or hold a `/`.".into(),
            ));
        }
        self.with("make the folder", async |f| {
            f.mkdir(&sftp::join(&dir, &name)).await
        })
    }

    /// Renames `path` to `name` in the same folder. Blocks.
    pub fn rename(&self, path: String, name: String) -> Result<(), ClientError> {
        let name = name.trim().to_owned();
        if !sftp::listed_name_ok(&name) {
            return Err(said(
                "Couldn't rename it".into(),
                "A name can't be empty, `.` or `..`, or hold a `/`.".into(),
            ));
        }
        let to = sftp::join(&sftp::parent(&path), &name);
        self.with("rename it", async |f| f.rename(&path, &to).await)
    }

    /// What the question before deleting the folder `path` says: how much
    /// goes with it. Blocks while it counts, and says so when it could not.
    pub fn folder_holds(&self, path: String) -> String {
        let counted = self.with("count what is inside", async |f| {
            f.walk(std::slice::from_ref(&path), sftp::COUNT_MAX).await
        });
        let inside = match counted {
            Ok((all, more)) => {
                let dirs = all.iter().filter(|(_, k)| *k == Kind::Folder).count() - 1;
                let files = all.len() - dirs - 1;
                format!(
                    "Everything inside goes with it, {}{files} file{} and {dirs} folder{}.",
                    if more { "more than " } else { "" },
                    if files == 1 { "" } else { "s" },
                    if dirs == 1 { "" } else { "s" },
                )
            }
            Err(_) => "Everything inside goes with it. Its contents couldn't be counted.".into(),
        };
        format!(
            "{inside} It's deleted from {} and can't be restored.",
            self.place.member
        )
    }

    /// Deletes a file or link, or a folder with everything it holds (a
    /// link inside is deleted as a link, and what it points to stays).
    /// Ask first, with [`Self::folder_holds`]. Blocks.
    pub fn delete(&self, path: String, folder: bool) -> Result<(), ClientError> {
        self.with("delete it", async |f| {
            if !folder {
                return f.remove_file(&path).await;
            }
            // Only ever everything inside: a list cut short would leave
            // a folder half deleted.
            let (all, more) = f.walk(std::slice::from_ref(&path), usize::MAX).await?;
            if more {
                return Err(FileError::Failed(sftp::TOO_LONG.into()));
            }
            // What a folder holds goes before the folder.
            for (p, kind) in all.iter().rev() {
                match kind {
                    Kind::Folder => f.remove_dir(p).await?,
                    _ => f.remove_file(p).await?,
                }
            }
            Ok(())
        })
    }

    /// Downloads `paths` (files or folders on the computer) into `folder`
    /// on the phone. Returns the transfer's id.
    pub fn download(&self, paths: Vec<String>, folder: String) -> u64 {
        let place: Arc<dyn Place> = self.place.clone();
        self.transfers
            .locked()
            .add(
                place,
                runtime().handle(),
                Way::Down(PathBuf::from(folder)),
                paths,
            )
            .id
    }

    /// Uploads `paths` (files or folders on the phone) into the folder
    /// `to` on the computer. Returns the transfer's id.
    pub fn upload(&self, paths: Vec<String>, to: String) -> u64 {
        let place: Arc<dyn Place> = self.place.clone();
        let paths = paths
            .iter()
            .map(|p| pace_ssh::names::from_os(std::ffi::OsStr::new(p)))
            .collect();
        self.transfers
            .locked()
            .add(place, runtime().handle(), Way::Up(to), paths)
            .id
    }

    /// Every transfer, newest last.
    pub fn transfers(&self) -> Vec<TransferInfo> {
        self.transfers
            .locked()
            .jobs
            .iter()
            .map(|j| Self::info(j))
            .collect()
    }

    /// One transfer as it stands now; `None` once it was cleared.
    pub fn transfer(&self, id: u64) -> Option<TransferInfo> {
        self.job(id).map(|j| Self::info(&j))
    }

    /// Stops a transfer. What it carried stays, for trying again.
    pub fn cancel(&self, id: u64) {
        if let Some(job) = self.job(id) {
            job.cancel();
        }
    }

    /// Tries a failed or canceled transfer again, carrying on from what
    /// it had done.
    pub fn retry(&self, id: u64) {
        self.transfers.locked().retry(runtime().handle(), id);
    }

    /// The answer to a transfer's question about a name; `all` holds for
    /// every name that clashes in it.
    pub fn answer(&self, id: u64, choice: ClashChoice, all: bool) {
        if let Some(job) = self.job(id) {
            job.answer(
                match choice {
                    ClashChoice::Replace => Choice::Replace,
                    ClashChoice::KeepBoth => Choice::KeepBoth,
                    ClashChoice::Skip => Choice::Skip,
                },
                all,
            );
        }
    }

    /// Folders on the computer an upload changed since the last call:
    /// one shown is listed again.
    pub fn touched(&self) -> Vec<String> {
        let t = self.transfers.locked();
        let mut touched = t.touched.locked();
        touched.drain(..).map(|(_, dir)| dir).collect()
    }

    /// Takes the transfers that are over off the list.
    pub fn clear_finished(&self) {
        self.transfers.locked().clear_finished();
    }

    /// Lets the connections go; transfers under way are canceled.
    pub fn close(&self) {
        self.place.quiet();
        for job in &self.transfers.locked().jobs {
            job.cancel();
        }
        if let Some(f) = runtime().block_on(self.browse.lock()).take() {
            runtime().spawn(async move { f.close().await });
        }
    }
}
