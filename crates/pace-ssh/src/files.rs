//! A host's files over SFTP, in-process: what the desktop app's file list
//! opens. It logs in as [`crate::client`] does (this device's key, and the
//! host's key checked against the roster at every connection), then asks
//! for the `sftp` subsystem every host serves beside its shells.
//!
//! What a host sends is hostile input until checked:
//!
//! - A listing's names are held to what a name can be ([`listed_name_ok`]):
//!   never `.`, `..`, empty, or holding a `/`, so a name cannot point the
//!   app at another folder, and never longer than [`NAME_MAX`] bytes.
//!   Control and bidirectional characters are kept (they are the file's
//!   real name) but shown as escapes ([`shown_name`]), and so is a byte
//!   of a name that is not UTF-8 ([`crate::names`]): the name still names
//!   the file, so it opens, downloads, renames and deletes as any other.
//! - One folder lists at most [`LIST_MAX`] entries whose names come to at
//!   most [`LIST_BYTES`], and every buffer is sized by what this side
//!   asked for, never by a size the host claims.
//! - A name saved on this device is made a plain name inside the folder
//!   it is saved in ([`local::name`], [`local::inside`]); a download
//!   writes a partial file it created itself and moves it into place, so
//!   a link already in the folder is replaced, never followed
//!   ([`local::open_part`], [`local::finish`]).

use crate::client::{self, Connected, Refused};
use pace_network::fleet::Roster;
use pace_network::lock::Locked;
use russh_sftp::{
    client::{Config, RawSftpSession, error::Error as SftpError},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinHandle,
};

/// The most entries one folder lists; past this the listing says it was
/// cut short.
pub const LIST_MAX: usize = 500_000;
/// The most bytes of names one folder lists, all names together: without
/// it, [`LIST_MAX`] names of [`NAME_MAX`] bytes would hold half a
/// gigabyte. Real folders of half a million files have names far shorter
/// than the 128 bytes each this allows on average. Past it the listing says
/// it was cut short.
pub const LIST_BYTES: usize = 64 * 1024 * 1024;
/// The longest name a listing may carry, in bytes. Real file systems stop
/// at 255; this leaves room for any of them and none for abuse.
pub const NAME_MAX: usize = 1024;
/// How far a count before a delete goes before it says "more than".
pub const COUNT_MAX: usize = 100_000;
/// The deepest a walk through a host's folders goes, a chosen folder
/// being the first level: far past any real tree. Each level's path holds
/// every name above it, so without this a host answering each listing with
/// one more folder would grow what is held here as the square of the
/// depth.
pub const DEPTH_MAX: usize = 64;
/// The most bytes of paths one walk holds, all of them together: a
/// million paths of 128 bytes.
pub const WALK_BYTES: usize = 128 * 1024 * 1024;
/// What a walk past [`DEPTH_MAX`] says, in a sentence.
pub const TOO_DEEP: &str = "That folder is nested more than 64 levels deep, too deep to go through \
                            here.";
/// What a walk past [`WALK_BYTES`] says, in a sentence.
pub const TOO_LONG: &str = "That folder holds too many files with long names to go through here at \
                            once. Choose a folder inside it.";
const _: () = assert!(DEPTH_MAX == 64, "TOO_DEEP names the limit in words");
/// Bytes asked for or sent in one request.
const PIECE: u32 = 128 * 1024;
/// Requests in flight at once, each [`PIECE`]: enough to fill a fast link
/// without waiting on each answer.
const IN_FLIGHT: usize = 32;
/// The largest packet this side reads: a [`PIECE`] of data and its
/// header, with room for a folder's piece of a listing.
const PACKET_MAX: u32 = 512 * 1024;
/// The SSH channel window this side offers, so a download is not held to
/// russh's default of 2 MiB in flight.
const WINDOW: u32 = 16 * 1024 * 1024;
/// How long one request may take: a request queued behind a window of
/// others on a slow link still answers well inside it.
const TIMEOUT_SECS: u64 = 60;

/// What something on the host is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// A folder.
    Folder,
    /// An ordinary file.
    File,
    /// A symbolic link, not followed by a listing.
    Link,
    /// A device, a socket, a pipe.
    Other,
}

/// What a listing or a `stat` says about one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    /// What it is: a folder, a file, a link or something else.
    pub kind: Kind,
    /// In bytes, as the host says: a number to show, never a size to
    /// allocate.
    pub size: u64,
    /// Unix seconds.
    pub modified: Option<u64>,
    /// The permission bits (`0o755`), when the host gave them.
    pub mode: Option<u32>,
}

impl Meta {
    fn of(attrs: &FileAttributes) -> Self {
        let kind = match attrs.permissions.map(|p| p & 0o170_000) {
            Some(0o040_000) => Kind::Folder,
            Some(0o100_000) => Kind::File,
            Some(0o120_000) => Kind::Link,
            Some(_) => Kind::Other,
            None => Kind::File,
        };
        Self {
            kind,
            size: attrs.size.unwrap_or(0),
            modified: attrs.mtime.map(u64::from),
            mode: attrs.permissions.map(|p| p & 0o7777),
        }
    }
}

/// One thing in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its name as the host has it: what every request about it uses.
    /// Show it with [`shown_name`].
    pub name: String,
    /// What the host says of it: its kind, size and when it changed.
    pub meta: Meta,
    /// The computer's system hides it: a Windows host's Hidden or System
    /// attribute, which SFTP has no field for ([`HIDDEN_MARK`]).
    pub system_hidden: bool,
}

impl Entry {
    /// Hidden: by its name's dot, or by the computer's own system.
    pub fn hidden(&self) -> bool {
        self.system_hidden || self.name.starts_with('.')
    }
}

/// How a host says that its system hides a file: a long name of exactly
/// this and the file's name. SFTP has no field for it, and this long name
/// is only ever read by the client that knows it.
pub const HIDDEN_MARK: &str = "hidden:";

/// Whether a name in a listing can be the name of something in that
/// folder: not empty, not `.` or `..`, no `/` or NUL, at most
/// [`NAME_MAX`] bytes. Anything else is left out of the listing.
pub fn listed_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name.len() <= NAME_MAX
        && !name.contains(['/', '\0'])
}

/// The longest name [`shown_name`] shows, in characters.
const SHOWN_NAME_MAX: usize = 255;

/// A name from a host as it may be drawn: each control or bidirectional
/// character as an escape (`\n`, `\x1B`, `\u{202E}`), so it can neither
/// move text nor turn it around and is still seen to be there, each byte
/// that is not UTF-8 as its escape too (`\xFF`), and cut at 255
/// characters with an ellipsis.
pub fn shown_name(name: &str) -> String {
    escape(name, Some(SHOWN_NAME_MAX))
}

/// Text from a host (a line of a file) with the escapes of
/// [`shown_name`], at any length.
pub fn escaped(text: &str) -> String {
    escape(text, None)
}

fn escape(text: &str, max: Option<usize>) -> String {
    let mut out = String::with_capacity(text.len().min(max.unwrap_or(usize::MAX / 8) * 4));
    for (n, c) in text.chars().enumerate() {
        if Some(n) == max {
            out.push('…');
            break;
        }
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x80 && pace_protocol::text::is_unsafe(c) => {
                out.push_str(&format!("\\x{:02X}", c as u32))
            }
            c if pace_protocol::text::is_unsafe(c) => {
                out.push_str(&format!("\\u{{{:X}}}", c as u32))
            }
            c => match crate::names::raw_byte(c) {
                // A byte of a name that is not UTF-8, as the host sent it.
                Some(byte) => out.push_str(&format!("\\x{byte:02X}")),
                None => out.push(c),
            },
        }
    }
    out
}

/// Whether [`shown_name`] changes `name`: it holds something that is
/// shown as an escape.
pub fn name_is_odd(name: &str) -> bool {
    name.chars()
        .any(|c| pace_protocol::text::is_unsafe(c) || crate::names::raw_byte(c).is_some())
}

/// A path on the host with `name` added.
pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The folder a path on the host is in; the root is its own.
pub fn parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_owned(),
        Some(at) => trimmed[..at].to_owned(),
    }
}

/// The last part of a path on the host.
pub fn file_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

/// What went wrong with a request, with the host's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileError {
    /// Nothing is at that path. The string is the host's own words.
    NotFound(String),
    /// The account on the host may not do that there.
    Denied(String),
    /// The disk it was written to is full.
    Full(String),
    /// The user's quota there is used up.
    Quota(String),
    /// Something of that name is already there.
    Exists(String),
    /// A folder that still holds something.
    NotEmpty(String),
    /// The host does not do this.
    Unsupported(String),
    /// The file changed while it was read: it ended early, or the host
    /// sent more than was asked.
    Changed(String),
    /// The file on this device changed while it was sent.
    ChangedHere(String),
    /// The connection is gone, or the host stopped answering.
    Lost(String),
    /// The person stopped it.
    Canceled,
    /// On this device: the file could not be read or written here.
    Local(String),
    /// Anything else the host refused, in its own words.
    Failed(String),
}

impl FileError {
    fn of(e: SftpError) -> Self {
        match e {
            SftpError::Status(status) => {
                let said = status.error_message.clone();
                let lower = said.to_lowercase();
                match status.status_code {
                    StatusCode::NoSuchFile => Self::NotFound(said),
                    StatusCode::PermissionDenied => Self::Denied(said),
                    StatusCode::OpUnsupported => Self::Unsupported(said),
                    StatusCode::NoConnection | StatusCode::ConnectionLost => Self::Lost(said),
                    StatusCode::Eof => Self::Changed(said),
                    _ if lower.contains("no space left") || lower.contains("os error 112") => {
                        Self::Full(said)
                    }
                    _ if lower.contains("quota") => Self::Quota(said),
                    _ if lower.contains("already exists") || lower.contains("file exists") => {
                        Self::Exists(said)
                    }
                    _ if lower.contains("not empty") => Self::NotEmpty(said),
                    _ => Self::Failed(said),
                }
            }
            SftpError::Timeout => Self::Lost("the computer stopped answering".into()),
            SftpError::IO(said) => Self::Lost(said),
            SftpError::UnexpectedBehavior(said) if said.contains("closed") => Self::Lost(said),
            SftpError::UnexpectedBehavior(said) if said.contains("dropped") => Self::Lost(said),
            other => Self::Failed(other.to_string()),
        }
    }

    /// The connection is gone: trying again on a new one may work.
    pub fn lost(&self) -> bool {
        matches!(self, Self::Lost(_))
    }

    /// The host's or the system's own words.
    pub fn said(&self) -> &str {
        match self {
            Self::NotFound(s)
            | Self::Denied(s)
            | Self::Full(s)
            | Self::Quota(s)
            | Self::Exists(s)
            | Self::NotEmpty(s)
            | Self::Unsupported(s)
            | Self::Changed(s)
            | Self::ChangedHere(s)
            | Self::Lost(s)
            | Self::Local(s)
            | Self::Failed(s) => s,
            Self::Canceled => "stopped",
        }
    }
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.said())
    }
}

type Result<T> = std::result::Result<T, FileError>;

/// How a listing went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Listing {
    /// Entries passed on.
    pub entries: usize,
    /// Entries left out: a name no folder can hold (see
    /// [`listed_name_ok`]).
    pub dropped: usize,
    /// Cut short at [`LIST_MAX`] entries or [`LIST_BYTES`] of names.
    pub truncated: bool,
}

/// An SFTP session on a host.
pub struct Files {
    sftp: Arc<RawSftpSession>,
    /// The SSH connection it runs on: none in tests, which talk to a
    /// server over a pipe.
    conn: Option<Connected>,
    home: String,
    /// The roster's key for the computer, which the connection logged in
    /// to (`client::still_trusted`); none in tests.
    host: Option<pace_network::Fingerprint>,
}

impl Files {
    /// Logs in to the roster's host `name` over `stream` (already
    /// connected to its SSH port) with this device's key, and starts SFTP.
    pub async fn open(
        stream: TcpStream,
        roster: Roster,
        name: &str,
        identity: &pace_network::Identity,
    ) -> std::result::Result<Self, Refused> {
        let host = client::host_key(&roster, name);
        let connected = client::connect(stream, roster, name, identity, Some(WINDOW)).await?;
        let mut channel = connected.channel(name).await?;
        if let Err(e) = channel.request_subsystem(true, "sftp").await {
            return Err(client::refused_here(&connected.notes)
                .unwrap_or_else(|| client::failed(&format!("{name} wouldn't serve files"), &e)));
        }
        if !client::answer(&mut channel).await {
            return Err(client::refused_here(&connected.notes).unwrap_or_else(|| {
                Refused::Failed(format!(
                    "{name} turned down the request for its files (SFTP)"
                ))
            }));
        }
        let mut files = Self::over(channel.into_stream())
            .await
            .map_err(|e| Refused::Failed(format!("{name} didn't start SFTP: {e}")))?;
        files.conn = Some(connected);
        files.host = host;
        Ok(files)
    }

    /// The roster's key for the computer these files are on.
    pub fn host(&self) -> Option<&pace_network::Fingerprint> {
        self.host.as_ref()
    }

    /// Starts SFTP over a stream that carries it.
    pub(crate) async fn over<S>(stream: S) -> Result<Self>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let config = Config {
            max_packet_len: PACKET_MAX,
            max_concurrent_reads: IN_FLIGHT,
            max_concurrent_writes: IN_FLIGHT,
            request_timeout_secs: TIMEOUT_SECS,
            ..Config::default()
        };
        let sftp = RawSftpSession::new_with_config(stream, config);
        sftp.init().await.map_err(FileError::of)?;
        let sftp = Arc::new(sftp);
        let home = first_name(sftp.realpath(".").await.map_err(FileError::of)?)?;
        Ok(Self {
            sftp,
            conn: None,
            home,
            host: None,
        })
    }

    /// The folder the host's user starts in.
    pub fn home(&self) -> &str {
        &self.home
    }

    /// The connection is gone.
    pub fn is_closed(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| c.handle.is_closed())
    }

    /// The reason the host gave for ending the connection, if it gave one.
    pub fn host_said(&self) -> Option<String> {
        self.conn
            .as_ref()
            .and_then(|c| c.notes.locked().disconnect.clone())
    }

    /// Ends the connection.
    pub async fn close(&self) {
        let _ = self.sftp.close_session();
        if let Some(c) = &self.conn {
            let _ = c
                .handle
                .disconnect(russh::Disconnect::ByApplication, "closed", "en")
                .await;
        }
    }

    /// `path` with links and `..` resolved, as the host sees it.
    pub async fn realpath(&self, path: &str) -> Result<String> {
        first_name(self.sftp.realpath(path).await.map_err(FileError::of)?)
    }

    /// Lists the folder `path`, handing each piece to `piece` as it
    /// arrives, so a large folder shows while it is still being read.
    pub async fn list(
        &self,
        path: &str,
        piece: &mut (dyn FnMut(Vec<Entry>) + Send),
    ) -> Result<Listing> {
        self.list_up_to(path, LIST_MAX, LIST_BYTES, piece).await
    }

    async fn list_up_to(
        &self,
        path: &str,
        max: usize,
        max_bytes: usize,
        piece: &mut (dyn FnMut(Vec<Entry>) + Send),
    ) -> Result<Listing> {
        let handle = self.sftp.opendir(path).await.map_err(FileError::of)?.handle;
        let mut listing = Listing::default();
        let mut bytes = 0usize;
        let outcome = loop {
            let name = match self.sftp.readdir(handle.as_str()).await {
                Ok(name) => name,
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break Ok(()),
                Err(e) => break Err(FileError::of(e)),
            };
            if name.files.is_empty() {
                break Ok(());
            }
            let mut kept = Vec::with_capacity(name.files.len().min(max - listing.entries));
            for file in name.files {
                if listing.entries + kept.len() >= max {
                    listing.truncated = true;
                    break;
                }
                if listed_name_ok(&file.filename) {
                    if bytes + file.filename.len() > max_bytes {
                        listing.truncated = true;
                        break;
                    }
                    bytes += file.filename.len();
                    kept.push(Entry {
                        meta: Meta::of(&file.attrs),
                        system_hidden: file
                            .longname
                            .strip_prefix(HIDDEN_MARK)
                            .is_some_and(|name| name == file.filename),
                        name: file.filename,
                    });
                } else if file.filename != "." && file.filename != ".." {
                    listing.dropped += 1;
                }
            }
            listing.entries += kept.len();
            piece(kept);
            if listing.truncated {
                break Ok(());
            }
        };
        let _ = self.sftp.close(handle).await;
        outcome.map(|()| listing)
    }

    /// What `path` is, following a link to what it points to.
    pub async fn stat(&self, path: &str) -> Result<Meta> {
        let attrs = self.sftp.stat(path).await.map_err(FileError::of)?;
        Ok(Meta::of(&attrs.attrs))
    }

    /// What `path` is, a link as a link.
    pub async fn lstat(&self, path: &str) -> Result<Meta> {
        let attrs = self.sftp.lstat(path).await.map_err(FileError::of)?;
        Ok(Meta::of(&attrs.attrs))
    }

    /// Makes the folder `path`. Its parent must exist.
    pub async fn mkdir(&self, path: &str) -> Result<()> {
        self.sftp
            .mkdir(path, FileAttributes::default())
            .await
            .map(drop)
            .map_err(FileError::of)
    }

    /// Renames or moves `from` to `to`, on the host.
    pub async fn rename(&self, from: &str, to: &str) -> Result<()> {
        self.sftp
            .rename(from, to)
            .await
            .map(drop)
            .map_err(FileError::of)
    }

    /// Removes a file, or a link (never what it points to).
    pub async fn remove_file(&self, path: &str) -> Result<()> {
        self.sftp
            .remove(path)
            .await
            .map(drop)
            .map_err(FileError::of)
    }

    /// Removes an empty folder.
    pub async fn remove_dir(&self, path: &str) -> Result<()> {
        self.sftp.rmdir(path).await.map(drop).map_err(FileError::of)
    }

    /// Up to `max` bytes from the start of the file `path`: whatever the
    /// host sends past what was asked is dropped.
    pub async fn read_head(&self, path: &str, max: usize) -> Result<Vec<u8>> {
        let handle = self
            .sftp
            .open(path, OpenFlags::READ, FileAttributes::default())
            .await
            .map_err(FileError::of)?
            .handle;
        let mut out = Vec::new();
        let outcome = loop {
            if out.len() >= max {
                break Ok(());
            }
            let want = (max - out.len()).min(PIECE as usize) as u32;
            match self
                .sftp
                .read(handle.as_str(), out.len() as u64, want)
                .await
            {
                Ok(data) if data.data.is_empty() => break Ok(()),
                Ok(data) => {
                    let take = data.data.len().min(want as usize);
                    out.extend_from_slice(&data.data[..take]);
                }
                Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => break Ok(()),
                Err(e) => break Err(FileError::of(e)),
            }
        };
        let _ = self.sftp.close(handle).await;
        outcome.map(|()| out)
    }

    /// Downloads the file `remote` into `to` from byte `start` (a partial
    /// file's length, to resume) to `size`, its size when the transfer
    /// began. `progress` hears the bytes done so far and stops the
    /// transfer by returning false. Reads `IN_FLIGHT` pieces ahead and
    /// writes them in order.
    pub async fn download(
        &self,
        remote: &str,
        to: &mut tokio::fs::File,
        start: u64,
        size: u64,
        progress: &mut (dyn FnMut(u64) -> bool + Send),
    ) -> Result<()> {
        let handle = self
            .sftp
            .open(remote, OpenFlags::READ, FileAttributes::default())
            .await
            .map_err(FileError::of)?
            .handle;
        let local = |e: std::io::Error| FileError::Local(e.to_string());
        let mut queue: VecDeque<(u64, u32, JoinHandle<_>)> = VecDeque::new();
        let mut next = start;
        let mut done = start;
        let outcome: Result<()> = async {
            to.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(local)?;
            loop {
                while queue.len() < IN_FLIGHT && next < size {
                    let len = (size - next).min(PIECE as u64) as u32;
                    let (sftp, h, at) = (self.sftp.clone(), handle.clone(), next);
                    queue.push_back((
                        at,
                        len,
                        tokio::spawn(async move { sftp.read(h, at, len).await }),
                    ));
                    next += len as u64;
                }
                let Some((at, len, task)) = queue.pop_front() else {
                    break;
                };
                let data = match task.await {
                    Ok(Ok(data)) => data.data,
                    Ok(Err(SftpError::Status(s))) if s.status_code == StatusCode::Eof => {
                        return Err(FileError::Changed("it ended early".into()));
                    }
                    Ok(Err(e)) => return Err(FileError::of(e)),
                    Err(e) => return Err(FileError::Failed(e.to_string())),
                };
                if data.len() > len as usize {
                    return Err(FileError::Changed(
                        "the computer sent more than was asked".into(),
                    ));
                }
                to.write_all(&data).await.map_err(local)?;
                // A short answer: the rest of that piece, one at a time.
                let mut at = at + data.len() as u64;
                let end = at - data.len() as u64 + len as u64;
                while at < end {
                    let want = (end - at) as u32;
                    let more = match self.sftp.read(handle.as_str(), at, want).await {
                        Ok(d) if !d.data.is_empty() && d.data.len() <= want as usize => d.data,
                        Ok(_) => return Err(FileError::Changed("it ended early".into())),
                        Err(SftpError::Status(s)) if s.status_code == StatusCode::Eof => {
                            return Err(FileError::Changed("it ended early".into()));
                        }
                        Err(e) => return Err(FileError::of(e)),
                    };
                    to.write_all(&more).await.map_err(local)?;
                    at += more.len() as u64;
                }
                done += len as u64;
                if !progress(done) {
                    return Err(FileError::Canceled);
                }
            }
            to.flush().await.map_err(local)?;
            Ok(())
        }
        .await;
        for (_, _, task) in queue {
            task.abort();
        }
        let _ = self.sftp.close(handle).await;
        outcome
    }

    /// Uploads `from` (a file on this device of `size` bytes) to `remote`
    /// from byte `start` (what a partial upload there already holds),
    /// with `IN_FLIGHT` writes outstanding. `progress` as for
    /// [`Files::download`].
    pub async fn upload(
        &self,
        from: &mut tokio::fs::File,
        remote: &str,
        start: u64,
        size: u64,
        progress: &mut (dyn FnMut(u64) -> bool + Send),
    ) -> Result<()> {
        let mut flags = OpenFlags::WRITE | OpenFlags::CREATE;
        if start == 0 {
            flags |= OpenFlags::TRUNCATE;
        }
        let attrs = FileAttributes {
            permissions: Some(0o644),
            ..FileAttributes::default()
        };
        let handle = self
            .sftp
            .open(remote, flags, attrs)
            .await
            .map_err(FileError::of)?
            .handle;
        let local = |e: std::io::Error| FileError::Local(e.to_string());
        let mut queue: VecDeque<(u64, JoinHandle<_>)> = VecDeque::new();
        let outcome: Result<()> = async {
            from.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(local)?;
            let mut at = start;
            let mut done = start;
            loop {
                if at < size && queue.len() < IN_FLIGHT {
                    let want = (size - at).min(PIECE as u64) as usize;
                    let mut buf = vec![0u8; want];
                    let mut filled = 0;
                    while filled < want {
                        match from.read(&mut buf[filled..]).await.map_err(local)? {
                            0 => break,
                            n => filled += n,
                        }
                    }
                    if filled < want {
                        return Err(FileError::ChangedHere("it got shorter".into()));
                    }
                    let (sftp, h, off) = (self.sftp.clone(), handle.clone(), at);
                    queue.push_back((
                        want as u64,
                        tokio::spawn(async move { sftp.write(h, off, buf).await }),
                    ));
                    at += want as u64;
                    continue;
                }
                let Some((len, task)) = queue.pop_front() else {
                    break;
                };
                match task.await {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => return Err(FileError::of(e)),
                    Err(e) => return Err(FileError::Failed(e.to_string())),
                }
                done += len;
                if !progress(done) {
                    return Err(FileError::Canceled);
                }
            }
            Ok(())
        }
        .await;
        for (_, task) in queue {
            task.abort();
        }
        let closed = self.sftp.close(handle).await;
        outcome?;
        closed.map(drop).map_err(FileError::of)
    }

    /// Sets the modified time of `path` (Unix seconds), as the original
    /// had it. Best effort: a host that will not is not an error.
    pub async fn set_modified(&self, path: &str, modified: u64) {
        let attrs = FileAttributes {
            atime: Some(modified as u32),
            mtime: Some(modified as u32),
            ..FileAttributes::empty()
        };
        let _ = self.sftp.setstat(path, attrs).await;
    }

    /// Everything under `paths`, a folder before what it holds; a link is
    /// one entry, never followed. Says so, and stops, past `max` entries
    /// (the `bool`). A tree deeper than [`DEPTH_MAX`] or whose paths come
    /// to more than [`WALK_BYTES`] is an error, never a shorter list, so a
    /// delete given what this returns has everything inside.
    pub async fn walk(&self, paths: &[String], max: usize) -> Result<(Vec<(String, Kind)>, bool)> {
        let mut out = Vec::new();
        let mut stack: Vec<(String, usize)> = Vec::new();
        let mut held = 0usize;
        for p in paths {
            let meta = self.lstat(p).await?;
            held += p.len();
            out.push((p.clone(), meta.kind));
            if meta.kind == Kind::Folder {
                stack.push((p.clone(), 1));
            }
        }
        while let Some((dir, depth)) = stack.pop() {
            let mut inside = Vec::new();
            self.list(&dir, &mut |piece| inside.extend(piece)).await?;
            for e in inside {
                if out.len() >= max {
                    return Ok((out, true));
                }
                let p = join(&dir, &e.name);
                held += p.len();
                if held > WALK_BYTES {
                    return Err(FileError::Failed(TOO_LONG.into()));
                }
                if e.meta.kind == Kind::Folder {
                    if depth >= DEPTH_MAX {
                        return Err(FileError::Failed(TOO_DEEP.into()));
                    }
                    stack.push((p.clone(), depth + 1));
                }
                out.push((p, e.meta.kind));
            }
        }
        Ok((out, false))
    }

    /// The SFTP session's own request timeout, for a test.
    #[cfg(test)]
    fn quick(&self) {
        self.sftp.set_timeout(2);
    }
}

fn first_name(name: russh_sftp::protocol::Name) -> Result<String> {
    name.files
        .into_iter()
        .next()
        .map(|f| f.filename)
        .filter(|n| !n.is_empty() && n.len() <= 4096)
        .ok_or_else(|| FileError::Failed("the computer gave no path".into()))
}

/// How long to wait before trying a dropped connection again, by how many
/// tries came before: soon at first, then every 15 seconds.
pub fn backoff(tries: u32) -> Duration {
    Duration::from_secs([1, 2, 4, 8, 15][tries.min(4) as usize])
}

/// Saving what came from a host on this device, without letting a name
/// or a link in the folder take it anywhere else.
pub mod local {
    use pace_protocol::share;
    use std::{
        io,
        path::{Component, Path, PathBuf},
    };

    /// The longest name made for a file saved here, in bytes: room left
    /// under the 255 a file system allows for Keep Both's ` (n)` and the
    /// partial file's `.` and `.pace-remote-part` ([`part`]).
    const LOCAL_MAX: usize = 220;
    const _: () = assert!(
        LOCAL_MAX + " (4294967295)".len() + ".".len() + PART.len() <= 255,
        "a partial file of a Keep Both name fits a file system's name"
    );

    /// What ends the name of a file still being downloaded.
    const PART: &str = ".pace-remote-part";

    /// A name from a host as a name to save under in a folder here, or
    /// `None` when nothing of it can be a name (`..`, `.`, empty). Path
    /// separators, control or bidirectional characters and bytes that
    /// were not UTF-8 on the host (`crate::names`) become `_`; on
    /// Windows so do `<>:"|?*`, a trailing dot or space is dropped, and a
    /// device name (`CON`, `nul.txt`) gets a `_` before it: the rule of
    /// [`share::refused_in_name`] and [`share::windows_device`], which
    /// a file dragged or dropped from another computer is held to too.
    pub fn name(remote: &str) -> Option<String> {
        name_for(remote, cfg!(windows))
    }

    pub(crate) fn name_for(remote: &str, windows: bool) -> Option<String> {
        let mut out: String = remote
            .chars()
            .map(|c| {
                if share::refused_in_name(c, windows) || crate::names::raw_byte(c).is_some() {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        if out.len() > LOCAL_MAX {
            let mut cut = LOCAL_MAX;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
        }
        if windows {
            let kept = out.trim_end_matches(['.', ' ']).len();
            out.truncate(kept);
            if share::windows_device(&out) {
                out.insert(0, '_');
            }
        }
        if out.is_empty() || out == "." || out == ".." {
            return None;
        }
        // One plain part, nothing else.
        let mut parts = Path::new(&out).components();
        match (parts.next(), parts.next()) {
            (Some(Component::Normal(_)), None) => Some(out),
            _ => None,
        }
    }

    /// `folder` with each of `parts` (names from the host, a folder's
    /// inside last) made a name by [`name`]: always inside `folder`, one
    /// level per part. `None` when a part can make no name.
    pub fn inside(folder: &Path, parts: &[&str]) -> Option<PathBuf> {
        let mut out = folder.to_path_buf();
        for part in parts {
            out.push(name(part)?);
        }
        (out.starts_with(folder)
            && out.components().count() == folder.components().count() + parts.len())
        .then_some(out)
    }

    /// A free name beside `target` for Keep Both: `report (2).pdf`, then
    /// `(3)`, and so on.
    pub fn keep_both(target: &Path) -> PathBuf {
        let stem = target
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = target
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        // A hidden file's leading dot stays its own.
        for n in 2..10_000 {
            let candidate = target.with_file_name(format!("{stem} ({n}){ext}"));
            if std::fs::symlink_metadata(&candidate).is_err() && !part(&candidate).exists() {
                return candidate;
            }
        }
        target.with_file_name(format!("{stem} ({}){ext}", std::process::id()))
    }

    /// The partial file a download of `target` writes into, beside it.
    pub fn part(target: &Path) -> PathBuf {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        target.with_file_name(format!(".{name}{PART}"))
    }

    /// Whether something is at `path`, a link counted as itself.
    pub fn exists(path: &Path) -> bool {
        std::fs::symlink_metadata(path).is_ok()
    }

    /// Free bytes for this user on the volume holding `dir`, when the
    /// system says.
    #[cfg(unix)]
    pub fn free_space(dir: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: a NUL-terminated path and a buffer statvfs fills on success.
        if unsafe { libc::statvfs(path.as_ptr(), st.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: statvfs succeeded, so it filled the buffer.
        let st = unsafe { st.assume_init() };
        #[allow(clippy::unnecessary_cast)] // the field types differ by platform
        Some(st.f_bavail as u64 * st.f_frsize as u64)
    }

    /// Free bytes for this user on the volume holding `dir`, when the
    /// system says.
    #[cfg(windows)]
    pub fn free_space(dir: &Path) -> Option<u64> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: a NUL-terminated path, and one out-pointer to a live u64.
        unsafe {
            windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                windows::core::PCWSTR(wide.as_ptr()),
                Some(&mut free),
                None,
                None,
            )
        }
        .ok()?;
        Some(free)
    }

    /// Makes the folders `parts` inside `root` (which must exist), each
    /// one a folder made here or already a folder; a link in the way is
    /// refused, never followed.
    pub fn make_dirs(root: &Path, parts: &[&str]) -> io::Result<PathBuf> {
        let mut at = root.to_path_buf();
        for part in parts {
            let n = name(part).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "a name no folder can have")
            })?;
            at.push(n);
            match std::fs::create_dir(&at) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let meta = std::fs::symlink_metadata(&at)?;
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} isn't a folder here", at.display()),
                ));
            }
        }
        Ok(at)
    }

    /// Opens the partial file for `target`: the one already there to
    /// carry on from (`resume`), or a new one this call creates, which
    /// refuses to open through a link. Returns it and how much it holds.
    pub fn open_part(target: &Path, resume: bool) -> io::Result<(std::fs::File, u64)> {
        let part = part(target);
        if resume
            && let Ok(meta) = std::fs::symlink_metadata(&part)
            && meta.is_file()
        {
            let file = std::fs::OpenOptions::new().write(true).open(&part)?;
            return Ok((file, meta.len()));
        }
        match std::fs::symlink_metadata(&part) {
            Ok(meta) if meta.is_dir() => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} is a folder", part.display()),
                ));
            }
            // A file or a link: removing it removes only itself.
            Ok(_) => std::fs::remove_file(&part)?,
            Err(_) => {}
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        Ok((file, 0))
    }

    /// Moves a finished partial file into place as `target`. What was at
    /// `target` (a file, or a link: the link itself) is replaced.
    pub fn finish(target: &Path) -> io::Result<()> {
        std::fs::rename(part(target), target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh_sftp::protocol::{Attrs, Data, File, Handle, Name, Status, Version};
    use russh_sftp::server::StatusReply;
    use std::collections::HashMap;
    use std::path::Path;

    /// A host that sends what it likes.
    struct Hostile {
        listing: Vec<Vec<File>>,
        /// Answers each read with this many bytes, whatever was asked.
        read_answer: usize,
    }

    fn attrs(mode: u32, size: u64) -> FileAttributes {
        FileAttributes {
            size: Some(size),
            permissions: Some(mode),
            mtime: Some(u32::MAX),
            ..FileAttributes::empty()
        }
    }

    impl russh_sftp::server::Handler for Hostile {
        type Error = StatusReply;
        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported.into()
        }
        async fn init(
            &mut self,
            _: u32,
            _: HashMap<String, String>,
        ) -> std::result::Result<Version, Self::Error> {
            Ok(Version::new())
        }
        async fn realpath(&mut self, id: u32, _: String) -> std::result::Result<Name, Self::Error> {
            Ok(Name {
                id,
                files: vec![File::dummy("/home/them")],
            })
        }
        async fn opendir(
            &mut self,
            id: u32,
            _: String,
        ) -> std::result::Result<Handle, Self::Error> {
            Ok(Handle {
                id,
                handle: "d".into(),
            })
        }
        async fn readdir(&mut self, id: u32, _: String) -> std::result::Result<Name, Self::Error> {
            if self.listing.is_empty() {
                return Err(StatusCode::Eof.into());
            }
            Ok(Name {
                id,
                files: self.listing.remove(0),
            })
        }
        async fn open(
            &mut self,
            id: u32,
            _: String,
            _: OpenFlags,
            _: FileAttributes,
        ) -> std::result::Result<Handle, Self::Error> {
            Ok(Handle {
                id,
                handle: "f".into(),
            })
        }
        async fn read(
            &mut self,
            id: u32,
            _: String,
            _: u64,
            _: u32,
        ) -> std::result::Result<Data, Self::Error> {
            Ok(Data {
                id,
                data: vec![b'x'; self.read_answer],
            })
        }
        async fn stat(&mut self, id: u32, _: String) -> std::result::Result<Attrs, Self::Error> {
            Ok(Attrs {
                id,
                attrs: attrs(0o100_644, u64::MAX),
            })
        }
        async fn close(&mut self, id: u32, _: String) -> std::result::Result<Status, Self::Error> {
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".into(),
                language_tag: "en".into(),
            })
        }
    }

    /// A host whose every folder holds one more folder, with a long name.
    #[derive(Default)]
    struct Endless {
        listed: bool,
    }

    impl russh_sftp::server::Handler for Endless {
        type Error = StatusReply;
        fn unimplemented(&self) -> Self::Error {
            StatusCode::OpUnsupported.into()
        }
        async fn init(
            &mut self,
            _: u32,
            _: HashMap<String, String>,
        ) -> std::result::Result<Version, Self::Error> {
            Ok(Version::new())
        }
        async fn realpath(&mut self, id: u32, _: String) -> std::result::Result<Name, Self::Error> {
            Ok(Name {
                id,
                files: vec![File::dummy("/home/them")],
            })
        }
        async fn lstat(&mut self, id: u32, _: String) -> std::result::Result<Attrs, Self::Error> {
            Ok(Attrs {
                id,
                attrs: attrs(0o040_755, 0),
            })
        }
        async fn opendir(
            &mut self,
            id: u32,
            _: String,
        ) -> std::result::Result<Handle, Self::Error> {
            self.listed = false;
            Ok(Handle {
                id,
                handle: "d".into(),
            })
        }
        async fn readdir(&mut self, id: u32, _: String) -> std::result::Result<Name, Self::Error> {
            if std::mem::replace(&mut self.listed, true) {
                return Err(StatusCode::Eof.into());
            }
            Ok(Name {
                id,
                files: vec![File::new("d".repeat(NAME_MAX), attrs(0o040_755, 0))],
            })
        }
        async fn close(&mut self, id: u32, _: String) -> std::result::Result<Status, Self::Error> {
            Ok(Status {
                id,
                status_code: StatusCode::Ok,
                error_message: "Ok".into(),
                language_tag: "en".into(),
            })
        }
    }

    /// A walk through a host's folders, as a delete takes it, ends with an
    /// error at [`DEPTH_MAX`] however deep the host says its folders go,
    /// never with a shorter list a delete would act on.
    #[tokio::test]
    async fn an_endless_tree_is_refused_not_cut_short() {
        let (ours, theirs) = tokio::io::duplex(1024 * 1024);
        russh_sftp::server::run(theirs, Endless::default()).await;
        let files = Files::over(ours).await.expect("a session");
        files.quick();
        let chosen = ["/home/them/x".to_owned()];
        let walked = files.walk(&chosen, usize::MAX);
        let walked = tokio::time::timeout(Duration::from_secs(60), walked)
            .await
            .expect("the walk ends");
        match walked {
            Err(FileError::Failed(said)) => assert_eq!(said, TOO_DEEP),
            other => panic!("walked {:?}", other.map(|(all, more)| (all.len(), more))),
        }
    }

    async fn hostile(host: Hostile) -> Files {
        let (ours, theirs) = tokio::io::duplex(1024 * 1024);
        russh_sftp::server::run(theirs, host).await;
        let files = Files::over(ours).await.expect("a session");
        files.quick();
        files
    }

    /// What a host's listing can make the app do: names that would point
    /// elsewhere (`..`, `a/b`, empty) are left out, one that would draw
    /// on the screen is shown as escapes, a size it claims sizes nothing,
    /// and a folder of endless entries stops at the cap.
    #[tokio::test]
    async fn a_hostile_listing_names_only_what_is_in_the_folder() {
        let file = |name: &str| File::new(name, attrs(0o100_644, u64::MAX));
        let forged = "evil\x1b[2J\r\nroot\u{202E}gnp.exe";
        let host = Hostile {
            listing: vec![
                vec![
                    file("."),
                    file(".."),
                    file(""),
                    file("a/b"),
                    file("../../etc/passwd"),
                    file("nul\0byte"),
                    file(&"n".repeat(NAME_MAX + 1)),
                    file("ok.txt"),
                    file(forged),
                    File::new("link", attrs(0o120_777, 7)),
                ],
                (0..400).map(|i| file(&format!("f{i}"))).collect(),
                (0..400).map(|i| file(&format!("g{i}"))).collect(),
                (0..50)
                    .map(|i| file(&format!("{i:02}{}", "x".repeat(NAME_MAX - 2))))
                    .collect(),
            ],
            read_answer: 200 * 1024,
        };
        let files = hostile(host).await;
        assert_eq!(files.home(), "/home/them");

        let mut got = Vec::new();
        let listing = files
            .list_up_to("/home/them", 500, LIST_BYTES, &mut |piece| {
                got.extend(piece)
            })
            .await
            .expect("a listing");
        assert!(listing.truncated);
        assert_eq!(got.len(), 500);
        assert_eq!(listing.dropped, 5);
        let names: Vec<_> = got.iter().take(3).map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["ok.txt", forged, "link"]);
        assert!(got.iter().all(|e| listed_name_ok(&e.name)));
        assert_eq!(got[0].meta.size, u64::MAX);
        assert_eq!(got[2].meta.kind, Kind::Link);

        // Drawn, the forged name moves and reverses nothing.
        let shown = shown_name(forged);
        assert_eq!(shown, "evil\\x1B[2J\\r\\nroot\\u{202E}gnp.exe");
        assert!(!shown.chars().any(pace_protocol::text::is_unsafe));
        assert!(name_is_odd(forged) && !name_is_odd("ok.txt"));
        assert_eq!(shown_name(&"é".repeat(1000)).chars().count(), 256);

        // Long names stop at the byte budget, well before the entry cap.
        let mut long = Vec::new();
        let listing = files
            .list_up_to("/home/them", 500, 10 * NAME_MAX, &mut |p| long.extend(p))
            .await
            .expect("a listing");
        assert!(listing.truncated);
        assert_eq!(long.len(), 10);

        // A host answering a small read with megabytes is held to the
        // amount asked for.
        let head = files.read_head("/home/them/ok.txt", 1000).await.unwrap();
        assert_eq!(head.len(), 1000);
    }

    /// A download that a host answers with more than it was asked stops,
    /// rather than writing what the host chose.
    #[tokio::test]
    async fn a_download_takes_no_more_than_it_asked_for() {
        let files = hostile(Hostile {
            listing: vec![],
            read_answer: 300 * 1024,
        })
        .await;
        let dir = std::env::temp_dir().join(format!("pace-ssh-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("out");
        let (file, _) = local::open_part(&target, false).unwrap();
        let mut file = tokio::fs::File::from_std(file);
        let got = files
            .download("/x", &mut file, 0, 1 << 20, &mut |_| true)
            .await;
        assert!(matches!(got, Err(FileError::Changed(_))), "{got:?}");
        assert!(std::fs::metadata(local::part(&target)).unwrap().len() == 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A name from a host saved here stays one name inside the folder it
    /// is saved in, on every system: no separator, `..`, drive, share or
    /// device name takes it anywhere else.
    #[test]
    fn a_saved_name_stays_inside_its_folder() {
        let folder = Path::new("/home/me/Downloads");
        for windows in [false, true] {
            for hostile in [
                "../x",
                "../../etc/passwd",
                "/etc/passwd",
                "a/../../b",
                "..\\..\\Windows\\system32",
                "C:\\Windows\\win.ini",
                "C:x",
                "\\\\server\\share\\x",
                "\\\\?\\C:\\x",
                "x\0y",
                "line\nbreak\u{202E}",
                "CON",
                "nul.txt",
                "com1",
                "name. . ",
                "a:stream",
                "ok.txt",
                // Bytes that were not UTF-8 on the host (`crate::names`).
                "caf\u{EFE9}/../\u{EFFF}",
            ] {
                let made = local::name_for(hostile, windows);
                if let Some(n) = &made {
                    assert!(!n.contains(['/', '\\', '\0']), "{hostile:?} → {n:?}");
                    assert!(!n.chars().any(pace_protocol::text::is_unsafe));
                    assert!(!n.chars().any(|c| crate::names::raw_byte(c).is_some()));
                    assert!(n != "." && n != "..");
                    if windows {
                        assert!(!n.contains(':'), "{hostile:?} → {n:?}");
                        assert!(!n.ends_with(['.', ' ']), "{hostile:?} → {n:?}");
                        assert!(!["CON", "NUL.TXT", "COM1"].contains(&n.to_uppercase().as_str()));
                    }
                }
            }
            for gone in ["..", ".", "", "/", "\\"] {
                let made = local::name_for(gone, windows);
                assert!(
                    made.is_none() || made.as_deref() == Some("_"),
                    "{gone:?} → {made:?}"
                );
            }
        }
        assert_eq!(local::name_for("a:b", false).as_deref(), Some("a:b"));
        assert_eq!(local::name_for("a:b", true).as_deref(), Some("a_b"));
        assert_eq!(
            local::name_for("CON.txt", true).as_deref(),
            Some("_CON.txt")
        );
        assert_eq!(local::name_for("..", false), None);
        assert_eq!(
            local::name_for("caf\u{EFE9}.txt", false).as_deref(),
            Some("caf_.txt")
        );

        // A folder's inside, part by part, never climbs out.
        let path = local::inside(folder, &["..", "x"]);
        assert_eq!(path, None);
        let path = local::inside(folder, &["a/../..", "..b", "c"]).unwrap();
        assert!(path.starts_with(folder));
        assert_eq!(path.components().count(), folder.components().count() + 3);
        assert_eq!(path, folder.join("a_.._..").join("..b").join("c"));
    }

    /// Saving over a link that is already in the folder replaces the link
    /// and writes nothing where it pointed; a folder that is a link is not
    /// gone into.
    #[cfg(unix)]
    #[test]
    fn a_link_in_the_folder_is_replaced_not_followed() {
        let base = std::env::temp_dir().join(format!("pace-ssh-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (folder, outside) = (base.join("Downloads"), base.join("outside"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let precious = outside.join("precious");
        std::fs::write(&precious, b"keep").unwrap();
        // The file the download is named for, and its partial file, are
        // links to something outside the folder.
        let target = folder.join("report.pdf");
        std::os::unix::fs::symlink(&precious, &target).unwrap();
        std::os::unix::fs::symlink(&precious, local::part(&target)).unwrap();

        let (mut file, held) = local::open_part(&target, true).unwrap();
        assert_eq!(held, 0, "a link is not a partial file to carry on");
        std::io::Write::write_all(&mut file, b"downloaded").unwrap();
        drop(file);
        local::finish(&target).unwrap();
        assert_eq!(std::fs::read(&precious).unwrap(), b"keep");
        assert_eq!(std::fs::read(&target).unwrap(), b"downloaded");
        assert!(
            !std::fs::symlink_metadata(&target)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        // A folder in a download that is a link here.
        std::os::unix::fs::symlink(&outside, folder.join("project")).unwrap();
        assert!(local::make_dirs(&folder, &["project", "src"]).is_err());
        assert!(!outside.join("src").exists());
        let made = local::make_dirs(&folder, &["other", "src"]).unwrap();
        assert_eq!(made, folder.join("other").join("src"));
        std::fs::remove_dir_all(&base).unwrap();
    }
}
