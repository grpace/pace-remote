//! The SFTP subsystem, on the host's own files, as the user `pace-host`
//! runs as. What `sftp`, modern `scp` and editors' file browsers speak.

use russh_sftp::{
    protocol::{
        Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Status, StatusCode, Version,
    },
    server::StatusReply,
};
use std::{
    collections::HashMap,
    io,
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Largest read answered at once; clients ask for 32 to 256 KiB.
const MAX_READ: u32 = 256 * 1024;

/// About how much of a directory one reply carries, in bytes. Clients
/// refuse a packet over 256 KiB (OpenSSH's and russh-sftp's limit), so a
/// large folder goes out in pieces, each answering one `readdir`.
const DIR_PIECE: usize = 128 * 1024;

enum Open {
    File(tokio::fs::File),
    /// A directory's entries not yet sent, last first.
    Dir(Vec<File>),
}

pub struct Sftp {
    home: PathBuf,
    handles: HashMap<String, Open>,
    next: u64,
}

impl Sftp {
    pub fn new(home: PathBuf) -> Self {
        Self {
            home,
            handles: HashMap::new(),
            next: 0,
        }
    }

    fn add(&mut self, open: Open) -> String {
        self.next += 1;
        let handle = self.next.to_string();
        self.handles.insert(handle.clone(), open);
        handle
    }

    fn file(&mut self, handle: &str) -> Result<&mut tokio::fs::File, StatusReply> {
        match self.handles.get_mut(handle) {
            Some(Open::File(f)) => Ok(f),
            _ => Err(StatusCode::Failure.with_message("no such open file")),
        }
    }

    /// A client path as a path here: relative paths start at home.
    fn local(&self, path: &str) -> PathBuf {
        #[cfg(windows)]
        let path = {
            // Clients write Windows paths as /C:/Users/...
            let trimmed = path.strip_prefix('/').unwrap_or(path);
            if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
                trimmed
            } else {
                path
            }
        };
        // A name that is not UTF-8 arrives as the text this host sent
        // for it (`crate::names`).
        let path = PathBuf::from(crate::names::to_os(path));
        if path.is_absolute() {
            path
        } else {
            self.home.join(path)
        }
    }
}

/// A path here as a client sees it. On Windows `C:\Users\you` is
/// `/C:/Users/you`; the `\\?\` that `canonicalize` puts before a drive
/// letter is dropped, or the client gets back `///?/C:/...`, a path it
/// cannot use.
fn remote(path: &Path) -> String {
    let text = crate::names::from_os(path.as_os_str());
    if cfg!(windows) {
        let text = match text.strip_prefix(r"\\?\") {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
            _ => &text,
        };
        format!("/{}", text.replace('\\', "/"))
    } else {
        text
    }
}

/// `..` and `.` resolved without touching the disk, for paths that do
/// not exist yet.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// An error as SFTP says it. Version 3 has codes only for a missing file
/// and a refusal, so the rest are a failure whose message starts with
/// words a client can tell apart (`pace_ssh::files::FileError` reads
/// them): a full disk, a quota, a name already taken, a folder not empty.
fn fail(e: io::Error) -> StatusReply {
    let (code, said) = match e.kind() {
        io::ErrorKind::NotFound => (StatusCode::NoSuchFile, None),
        io::ErrorKind::PermissionDenied => (StatusCode::PermissionDenied, None),
        io::ErrorKind::StorageFull => (StatusCode::Failure, Some("no space left")),
        io::ErrorKind::QuotaExceeded => (StatusCode::Failure, Some("quota exceeded")),
        io::ErrorKind::AlreadyExists => (StatusCode::Failure, Some("already exists")),
        io::ErrorKind::DirectoryNotEmpty => (StatusCode::Failure, Some("not empty")),
        _ => (StatusCode::Failure, None),
    };
    match said {
        Some(said) => code.with_message(format!("{said}: {e}")),
        None => code.with_message(e.to_string()),
    }
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: "Ok".to_owned(),
        language_tag: "en-US".to_owned(),
    }
}

/// Applies the attributes a client set: size, permissions, times.
/// Whether Windows itself hides this from a person: its Hidden or System
/// attribute, as the junctions and `NTUSER.DAT` in a profile have. Elsewhere
/// only a name decides, and the client reads the dot.
#[cfg(windows)]
fn windows_hidden(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    entry
        .metadata()
        .is_ok_and(|meta| meta.file_attributes() & (HIDDEN | SYSTEM) != 0)
}

#[cfg(not(windows))]
fn windows_hidden(_entry: &std::fs::DirEntry) -> bool {
    false
}

fn apply_attrs(path: &Path, attrs: &FileAttributes) -> io::Result<()> {
    if let Some(size) = attrs.size {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)?
            .set_len(size)?;
    }
    #[cfg(unix)]
    if let Some(mode) = attrs.permissions {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777))?;
    }
    if let (Some(atime), Some(mtime)) = (attrs.atime, attrs.mtime) {
        let time = |secs: u32| UNIX_EPOCH + Duration::from_secs(secs as u64);
        crate::times::open(path)?.set_times(
            std::fs::FileTimes::new()
                .set_accessed(time(atime))
                .set_modified(time(mtime)),
        )?;
    }
    Ok(())
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusReply;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported.into()
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut options = std::fs::OpenOptions::from(pflags);
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode & 0o777);
        }
        #[cfg(not(unix))]
        let _ = attrs;
        let file = tokio::fs::OpenOptions::from(options)
            .open(self.local(&filename))
            .await
            .map_err(fail)?;
        Ok(Handle {
            id,
            handle: self.add(Open::File(file)),
        })
    }

    async fn close(&mut self, id: u32, handle: String) -> Result<Status, Self::Error> {
        if let Some(Open::File(mut f)) = self.handles.remove(&handle) {
            f.flush().await.map_err(fail)?;
        }
        Ok(ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let file = self.file(&handle)?;
        file.seek(io::SeekFrom::Start(offset)).await.map_err(fail)?;
        let mut data = vec![0u8; len.min(MAX_READ) as usize];
        let mut filled = 0;
        while filled < data.len() {
            match file.read(&mut data[filled..]).await.map_err(fail)? {
                0 => break,
                n => filled += n,
            }
        }
        if filled == 0 {
            return Err(StatusCode::Eof.into());
        }
        data.truncate(filled);
        Ok(Data { id, data })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: String,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let file = self.file(&handle)?;
        file.seek(io::SeekFrom::Start(offset)).await.map_err(fail)?;
        file.write_all(&data).await.map_err(fail)?;
        Ok(ok(id))
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let meta = tokio::fs::symlink_metadata(self.local(&path))
            .await
            .map_err(fail)?;
        Ok(Attrs {
            id,
            attrs: (&meta).into(),
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let meta = tokio::fs::metadata(self.local(&path)).await.map_err(fail)?;
        Ok(Attrs {
            id,
            attrs: (&meta).into(),
        })
    }

    async fn fstat(&mut self, id: u32, handle: String) -> Result<Attrs, Self::Error> {
        let meta = self.file(&handle)?.metadata().await.map_err(fail)?;
        Ok(Attrs {
            id,
            attrs: (&meta).into(),
        })
    }

    async fn setstat(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let path = self.local(&path);
        tokio::task::spawn_blocking(move || apply_attrs(&path, &attrs))
            .await
            .map_err(|e| StatusCode::Failure.with_message(e.to_string()))?
            .map_err(fail)?;
        Ok(ok(id))
    }

    async fn fsetstat(
        &mut self,
        id: u32,
        handle: String,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let file = self.file(&handle)?;
        if let Some(size) = attrs.size {
            file.set_len(size).await.map_err(fail)?;
        }
        let std_file = file.try_clone().await.map_err(fail)?.into_std().await;
        tokio::task::spawn_blocking(move || -> io::Result<()> {
            #[cfg(unix)]
            if let Some(mode) = attrs.permissions {
                use std::os::unix::fs::PermissionsExt;
                std_file.set_permissions(std::fs::Permissions::from_mode(mode & 0o7777))?;
            }
            if let (Some(atime), Some(mtime)) = (attrs.atime, attrs.mtime) {
                let time = |secs: u32| UNIX_EPOCH + Duration::from_secs(secs as u64);
                std_file.set_times(
                    std::fs::FileTimes::new()
                        .set_accessed(time(atime))
                        .set_modified(time(mtime)),
                )?;
            }
            Ok(())
        })
        .await
        .map_err(|e| StatusCode::Failure.with_message(e.to_string()))?
        .map_err(fail)?;
        Ok(ok(id))
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        let dir = self.local(&path);
        // One trip to the blocking pool for the whole folder, not one per
        // entry: a folder of 20,000 lists in milliseconds.
        let mut files = tokio::task::spawn_blocking(move || -> io::Result<Vec<File>> {
            let entries = std::fs::read_dir(&dir)?;
            let mut files = Vec::new();
            for name in [".", ".."] {
                if let Ok(meta) = std::fs::metadata(dir.join(name)) {
                    files.push(File::new(name, (&meta).into()));
                }
            }
            for entry in entries {
                let entry = entry?;
                // A link is described as a link, not what it points to.
                let attrs = match entry.metadata() {
                    Ok(meta) => (&meta).into(),
                    Err(_) => FileAttributes::default(),
                };
                // A name that is not UTF-8 goes as text that names it
                // still, so the client can ask for the file it was shown.
                let mut file = File::new(crate::names::from_os(&entry.file_name()), attrs);
                if windows_hidden(&entry) {
                    file.longname = format!("{}{}", crate::files::HIDDEN_MARK, file.filename);
                }
                files.push(file);
            }
            Ok(files)
        })
        .await
        .map_err(|e| StatusCode::Failure.with_message(e.to_string()))?
        .map_err(fail)?;
        files.reverse();
        Ok(Handle {
            id,
            handle: self.add(Open::Dir(files)),
        })
    }

    async fn readdir(&mut self, id: u32, handle: String) -> Result<Name, Self::Error> {
        match self.handles.get_mut(&handle) {
            Some(Open::Dir(left)) if left.is_empty() => Err(StatusCode::Eof.into()),
            Some(Open::Dir(left)) => {
                let mut files = Vec::new();
                let mut bytes = 0;
                while bytes < DIR_PIECE
                    && let Some(file) = left.pop()
                {
                    // The name twice (in the long name too) and the rest.
                    bytes += file.filename.len() * 2 + 96;
                    files.push(file);
                }
                Ok(Name { id, files })
            }
            _ => Err(StatusCode::Failure.with_message("no such open directory")),
        }
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        tokio::fs::remove_file(self.local(&filename))
            .await
            .map_err(fail)?;
        Ok(ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        let path = self.local(&path);
        tokio::fs::create_dir(&path).await.map_err(fail)?;
        #[cfg(unix)]
        if let Some(mode) = attrs.permissions {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                tokio::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o7777))
                    .await;
        }
        #[cfg(not(unix))]
        let _ = attrs;
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        tokio::fs::remove_dir(self.local(&path))
            .await
            .map_err(fail)?;
        Ok(ok(id))
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let local = self.local(if path.is_empty() { "." } else { &path });
        let resolved = match tokio::fs::canonicalize(&local).await {
            Ok(p) => p,
            Err(_) => normalize(&local),
        };
        Ok(Name {
            id,
            files: vec![File::dummy(remote(&resolved))],
        })
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> Result<Status, Self::Error> {
        let to = self.local(&newpath);
        tokio::fs::rename(self.local(&oldpath), &to)
            .await
            .map_err(fail)?;
        // An app's upload lands by this rename: it came from another
        // computer, and the system here should warn before it is opened.
        if oldpath.ends_with(".pace-remote-part")
            && let Err(e) = crate::mark::from_another_computer(&to)
        {
            tracing::debug!("could not mark an uploaded file as from elsewhere: {e}");
        }
        Ok(ok(id))
    }

    async fn readlink(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let target = tokio::fs::read_link(self.local(&path))
            .await
            .map_err(fail)?;
        Ok(Name {
            id,
            files: vec![File::dummy(remote(&target))],
        })
    }

    async fn symlink(
        &mut self,
        id: u32,
        linkpath: String,
        targetpath: String,
    ) -> Result<Status, Self::Error> {
        // OpenSSH's client and server send these in the other order from
        // the draft; the first is what the link points to.
        #[cfg(unix)]
        {
            tokio::fs::symlink(crate::names::to_os(&linkpath), self.local(&targetpath))
                .await
                .map_err(fail)?;
            Ok(ok(id))
        }
        #[cfg(not(unix))]
        {
            let _ = (id, linkpath, targetpath);
            Err(StatusCode::OpUnsupported.into())
        }
    }
}
