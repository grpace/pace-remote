//! Putting a verified archive in place, and taking it back out.
//!
//! An install is a folder of programs, or on Linux one AppImage file that
//! holds them. Everything happens in the directory the programs, or that
//! file, are in, so every move is a rename on one file system:
//!
//! | Path | What |
//! |---|---|
//! | `.pace-remote-staging/` | The download, unpacked, and a lock while an update runs |
//! | `.pace-remote-previous/` | The files the last update replaced, and `previous.json` naming their version |
//!
//! On Linux and macOS the old file is hard-linked into the previous
//! version first, then the new one is renamed over it: each program is
//! replaced in one step, and a running program keeps its old file. On
//! Windows a running `.exe` can be renamed but not overwritten, so the
//! old file is renamed aside into the previous version, then the new one
//! is moved in.
//!
//! A Linux release is an AppImage. A copy that runs from one replaces
//! that one file with the new one. A folder of programs (an AppImage
//! unpacked with `--appimage-extract`, or a build from source) has the
//! new file unpack itself and takes the programs and libraries out of it.
//!
//! A Mac release is a disk image holding the app. A copy that runs from
//! an app bundle replaces the whole bundle with the one in the image
//! (`crate::bundle`): the old bundle is renamed into the previous version
//! and the new one renamed into its place, so the folder the bundle is in
//! must be the person's to write (`/Applications` is, for an
//! administrator). Where the file system can, the two trade places in one
//! step (`renamex_np`), so no moment leaves the folder without an app.
//!
//! A swap can stop anywhere, a power cut included. Its record is on disk
//! before the first file moves, with a mark that it is under way; the mark
//! goes when the last file is in place. A program that starts and finds
//! the mark puts the previous version back ([`Install::undo_interrupted`]).

use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// The programs every release archive must hold; they are replaced
/// together.
pub const PROGRAMS: [&str; 4] = ["pace-remote", "pace", "pace-host", "pace-viewer"];

/// A program a release carries when it was built with Go: the Tailscale
/// node built into Pace Remote. A copy that has it gets the new one with
/// the rest, since Tailscale's security fixes arrive this way.
pub const NODE_PROGRAM: &str = "pace-tailnet";

const STAGING: &str = ".pace-remote-staging";
const PREVIOUS: &str = ".pace-remote-previous";
const PREVIOUS_RECORD: &str = "previous.json";
/// Beside the record while files are being moved.
const SWAPPING: &str = "swapping";
/// Programs of an older version that were still running when an update
/// cleared it (Windows cannot delete those), until they stop.
const HELD: &str = ".pace-remote-held";
/// Largest total a release archive may unpack to.
const UNPACKED_LIMIT: u64 = 2 << 30;

/// Why an update could not be installed or undone.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// A file or folder could not be read, written or moved.
    #[error("{what} {}: {source}", path.display())]
    Io {
        /// What was being done, as the message begins ("cannot write").
        what: &'static str,
        /// The file or folder.
        path: PathBuf,
        /// The system's error.
        #[source]
        source: io::Error,
    },
    /// The download is not an archive of the kind this system installs, or
    /// it is damaged.
    #[error("the archive cannot be unpacked: {0}")]
    BadArchive(String),
    /// The archive lacks one of the programs a release always has.
    #[error("the archive has no {0}, so it is not a complete release")]
    MissingProgram(String),
    /// Another update holds the lock here, for this many seconds so far.
    #[error("another update is running here (started {0} seconds ago)")]
    Busy(u64),
    /// No previous version was kept, so there is nothing to roll back to.
    #[error("there is no previous version to go back to: no update has replaced one here")]
    NoPrevious,
}

fn io(what: &'static str, path: &Path) -> impl FnOnce(io::Error) -> InstallError {
    let path = path.to_owned();
    move |source| InstallError::Io { what, path, source }
}

/// The name of a program file on this platform.
pub fn program_file(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// What the previous version was, and what undoing the last update means.
#[derive(Debug, Serialize, Deserialize)]
struct Previous {
    version: String,
    /// Files the update replaced: their old copies are in the previous
    /// version's directory.
    replaced: Vec<String>,
    /// Files the update added, which going back removes.
    added: Vec<String>,
    /// On a Mac: the new app bundle's identity on disk, while it waits in
    /// the previous version's folder to trade places with the old one.
    /// Whatever holds that name afterwards tells which side of the trade a
    /// swap stopped on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_bundle: Option<u64>,
}

/// Writes a file and has it on the disk before returning.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Has a directory's entries on the disk, where the system can say so.
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// For trying a stopped update: in a build with the test keys,
/// `PACE_UPDATE_DIE_AFTER=N` stops the process dead after the Nth file of
/// a swap, as a power cut would.
#[cfg(feature = "test-keys")]
fn die_after(moved: usize) {
    if std::env::var("PACE_UPDATE_DIE_AFTER").is_ok_and(|n| n.parse() == Ok(moved)) {
        std::process::abort();
    }
}
#[cfg(not(feature = "test-keys"))]
fn die_after(_moved: usize) {}

/// Trades two paths in one step, on a Mac. `false` where the file system
/// cannot, with nothing changed.
#[cfg(target_os = "macos")]
fn trade_places(a: &Path, b: &Path) -> io::Result<bool> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let name = |p: &Path| {
        CString::new(p.as_os_str().as_bytes())
            .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    };
    let (a, b) = (name(a)?, name(b)?);
    // SAFETY: two NUL-terminated paths that live across the call.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL) => Ok(false),
        _ => Err(error),
    }
}

/// A file's or folder's identity on its disk, which a rename keeps.
#[cfg(target_os = "macos")]
fn identity(path: &Path) -> io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(fs::metadata(path)?.ino())
}

/// The directory the programs are installed in.
#[derive(Debug, Clone)]
pub struct Install {
    /// The directory itself.
    pub dir: PathBuf,
    /// The name of the AppImage in `dir`, when this copy is that one file
    /// and not a folder of programs.
    pub appimage: Option<String>,
    /// The name of the Mac app bundle in `dir` (`Pace Remote.app`), when
    /// this copy runs from one: the bundle is replaced whole.
    pub bundle: Option<String>,
    /// A folder of programs that a Mac's disk image may update: the copy
    /// its system service runs from, which holds some of the app's
    /// programs and is not an app.
    pub takes_disk_image: bool,
}

/// Whether a download is an AppImage: a program with the format's mark.
pub fn is_appimage(bytes: &[u8]) -> bool {
    bytes.len() > 11 && bytes.starts_with(b"\x7fELF") && &bytes[8..11] == b"AI\x02"
}

/// Where an AppImage keeps its programs and their libraries.
#[cfg(unix)]
const APPIMAGE_PROGRAMS: &str = "squashfs-root/usr/bin";

/// An unpacked release, ready to swap in.
#[derive(Debug)]
pub struct Staged {
    dir: PathBuf,
    files: Vec<String>,
}

/// Held while an update runs; dropping it lets the next one start. The
/// system's own lock on a file: it ends with the process that holds it,
/// so one that died, or a power cut, leaves nothing to wait for.
#[derive(Debug)]
pub struct Lock(#[allow(dead_code, reason = "held for the lock, never read")] fs::File);

impl Install {
    /// Where the running program is installed.
    pub fn of_running_program() -> Result<Self, InstallError> {
        if let Some(app) = crate::appimage::running()
            && let (Some(dir), Some(name)) = (app.file.parent(), app.file.file_name())
        {
            return Ok(Self {
                dir: dir.to_owned(),
                appimage: Some(name.to_string_lossy().into_owned()),
                bundle: None,
                takes_disk_image: false,
            });
        }
        let exe = std::env::current_exe().map_err(io("cannot find", Path::new("this program")))?;
        let exe = exe.canonicalize().unwrap_or(exe);
        if let Some((dir, name)) = crate::bundle::of_program(&exe) {
            return Ok(Self {
                dir,
                appimage: None,
                bundle: Some(name),
                takes_disk_image: false,
            });
        }
        let dir = exe
            .parent()
            .ok_or_else(|| {
                io("cannot find the directory of", &exe)(io::ErrorKind::NotFound.into())
            })?
            .to_owned();
        // Windows' canonical form starts with \\?\, which some tools refuse.
        #[cfg(windows)]
        let dir = PathBuf::from(
            dir.to_string_lossy()
                .strip_prefix(r"\\?\")
                .map_or_else(|| dir.to_string_lossy().into_owned(), str::to_owned),
        );
        Ok(Self {
            dir,
            appimage: None,
            bundle: None,
            takes_disk_image: false,
        })
    }

    /// What this install is, for a sentence: the AppImage file, or the
    /// folder of programs.
    pub fn place(&self) -> PathBuf {
        match self.appimage.as_ref().or(self.bundle.as_ref()) {
            Some(name) => self.dir.join(name),
            None => self.dir.clone(),
        }
    }

    fn staging(&self) -> PathBuf {
        self.dir.join(STAGING)
    }

    fn previous(&self) -> PathBuf {
        self.dir.join(PREVIOUS)
    }

    /// Takes the update lock, so two updates never run at once. Also checks
    /// the install directory can be written at all.
    pub fn lock(&self) -> Result<Lock, InstallError> {
        let staging = self.staging();
        fs::create_dir_all(&staging).map_err(io("cannot write to", &self.dir))?;
        let path = staging.join("lock");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io("cannot write to", &staging))?;
        match file.try_lock() {
            Ok(()) => {
                // When this one started, for the next to say.
                let _ = file.set_modified(SystemTime::now());
                Ok(Lock(file))
            }
            Err(fs::TryLockError::WouldBlock) => {
                let age = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| SystemTime::now().duration_since(t).ok())
                    .unwrap_or_default();
                Err(InstallError::Busy(age.as_secs()))
            }
            Err(fs::TryLockError::Error(e)) => Err(io("cannot lock", &path)(e)),
        }
    }

    /// Whether an update stopped part way through putting its files in
    /// place.
    pub fn interrupted(&self) -> bool {
        self.previous().join(SWAPPING).exists()
    }

    /// Puts the previous version back if an update stopped part way, and
    /// says which version that was. `Ok(None)` when none did; an update
    /// still running holds the lock and is left to finish.
    pub fn undo_interrupted(&self) -> Result<Option<String>, InstallError> {
        if !self.interrupted() {
            return Ok(None);
        }
        let _lock = match self.lock() {
            Ok(lock) => lock,
            Err(InstallError::Busy(_)) => return Ok(None),
            Err(e) => return Err(e),
        };
        // It may have finished while the lock was being taken.
        if !self.interrupted() {
            return Ok(None);
        }
        self.rollback().map(Some)
    }

    /// Unpacks a release (an AppImage, or a `.tar.zst` with the programs
    /// at its top level) into the staging directory. Call it only on one
    /// that passed [`crate::Artifact::check`]: a folder install runs the
    /// AppImage to have it unpack itself.
    pub fn stage(&self, archive: &[u8], _lock: &Lock) -> Result<Staged, InstallError> {
        let dir = self.staging().join("new");
        if dir.exists() {
            fs::remove_dir_all(&dir).map_err(io("cannot clear", &dir))?;
        }
        // Old files Windows could not delete while they ran, and old app
        // bundles a roll back set aside.
        if let Ok(entries) = fs::read_dir(self.staging()) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("old-") {
                    let _ = fs::remove_file(entry.path());
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        fs::create_dir_all(&dir).map_err(io("cannot create", &dir))?;
        if let Some(name) = &self.bundle {
            crate::bundle::stage(
                archive,
                &self.dir.join(name),
                &self.staging(),
                &dir.join(name),
            )?;
            return Ok(Staged {
                dir,
                files: vec![name.clone()],
            });
        }
        if crate::bundle::is_disk_image(archive) && self.takes_disk_image {
            // Only the programs this folder already holds.
            let files: Vec<String> = PROGRAMS
                .iter()
                .chain([&NODE_PROGRAM])
                .map(|p| program_file(p))
                .filter(|name| self.dir.join(name).is_file())
                .collect();
            if files.is_empty() {
                return Err(InstallError::MissingProgram(program_file("pace-host")));
            }
            crate::bundle::stage_programs(archive, &self.dir, &files, &self.staging(), &dir)?;
            return Ok(Staged { dir, files });
        }
        if crate::bundle::is_disk_image(archive) {
            return Err(InstallError::BadArchive(
                "it is a Mac disk image, which only a copy that runs from the Mac app takes".into(),
            ));
        }
        if is_appimage(archive) {
            return self.stage_appimage(archive, dir);
        }
        if self.appimage.is_some() {
            return Err(InstallError::BadArchive(
                "this copy is one AppImage file, and the release is an archive of programs".into(),
            ));
        }
        let bad = |e: &dyn std::fmt::Display| InstallError::BadArchive(e.to_string());
        let zstd = ruzstd::decoding::StreamingDecoder::new(archive).map_err(|e| bad(&e))?;
        let mut tar = tar::Archive::new(zstd.take(UNPACKED_LIMIT));
        let mut files = Vec::new();
        for entry in tar.entries().map_err(|e| bad(&e))? {
            let mut entry = entry.map_err(|e| bad(&e))?;
            let path = entry.path().map_err(|e| bad(&e))?.into_owned();
            let name = match (path.components().count(), path.file_name()) {
                (1, Some(name)) => name.to_string_lossy().into_owned(),
                _ => {
                    return Err(InstallError::BadArchive(format!(
                        "it holds {}, which is not a file at its top level",
                        path.display()
                    )));
                }
            };
            if !entry.header().entry_type().is_file() || name.starts_with('.') {
                return Err(InstallError::BadArchive(format!(
                    "it holds {name}, which is not a plain file"
                )));
            }
            let out = dir.join(&name);
            entry.unpack(&out).map_err(io("cannot write", &out))?;
            #[cfg(unix)]
            if PROGRAMS
                .iter()
                .chain([&NODE_PROGRAM])
                .any(|p| program_file(p) == name)
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&out, fs::Permissions::from_mode(0o755))
                    .map_err(io("cannot mark as a program", &out))?;
            }
            files.push(name);
        }
        for program in PROGRAMS {
            if !files.contains(&program_file(program)) {
                return Err(InstallError::MissingProgram(program_file(program)));
            }
        }
        Ok(Staged { dir, files })
    }

    /// Stages a release that is an AppImage: the file itself for a copy
    /// that is one, the programs and libraries inside it for a folder.
    #[cfg(unix)]
    fn stage_appimage(&self, appimage: &[u8], dir: PathBuf) -> Result<Staged, InstallError> {
        use std::os::unix::fs::PermissionsExt;
        let program = |path: &Path| {
            fs::write(path, appimage).map_err(io("cannot write", path))?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o755))
                .map_err(io("cannot mark as a program", path))
        };
        if let Some(name) = &self.appimage {
            program(&dir.join(name))?;
            return Ok(Staged {
                dir,
                files: vec![name.clone()],
            });
        }
        // The AppImage unpacks itself (its runtime needs nothing of the
        // system for that), into squashfs-root where it is run.
        let unpack = self.staging().join("unpack");
        if unpack.exists() {
            fs::remove_dir_all(&unpack).map_err(io("cannot clear", &unpack))?;
        }
        fs::create_dir_all(&unpack).map_err(io("cannot create", &unpack))?;
        let file = unpack.join("release.AppImage");
        program(&file)?;
        let out = std::process::Command::new(&file)
            .arg("--appimage-extract")
            .current_dir(&unpack)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(io("cannot run", &file))?;
        if !out.status.success() {
            return Err(InstallError::BadArchive(format!(
                "the AppImage did not unpack itself ({}): {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        let programs = unpack.join(APPIMAGE_PROGRAMS);
        let mut files = Vec::new();
        for entry in fs::read_dir(&programs).map_err(io("cannot read", &programs))? {
            let entry = entry.map_err(io("cannot read", &programs))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let plain = entry.file_type().is_ok_and(|t| t.is_file());
            if !plain || name.starts_with('.') {
                return Err(InstallError::BadArchive(format!(
                    "it holds {name}, which is not a plain file"
                )));
            }
            let to = dir.join(&name);
            fs::rename(entry.path(), &to).map_err(io("cannot write", &to))?;
            files.push(name);
        }
        let _ = fs::remove_dir_all(&unpack);
        for program in PROGRAMS {
            if !files.contains(&program_file(program)) {
                return Err(InstallError::MissingProgram(program_file(program)));
            }
        }
        Ok(Staged { dir, files })
    }

    #[cfg(not(unix))]
    fn stage_appimage(&self, _appimage: &[u8], _dir: PathBuf) -> Result<Staged, InstallError> {
        Err(InstallError::BadArchive(
            "it is an AppImage, which is a Linux program".into(),
        ))
    }

    /// Deletes the version before the last one. A program of it may still
    /// be running: what holds a computer's kept shells is started by one
    /// version of the host and outlives the next. On Windows a running
    /// program cannot be deleted, only moved, so one that will not go is
    /// set aside in a folder of its own, which every later update tries to
    /// empty again.
    fn clear_previous(&self, previous: &Path) -> Result<(), InstallError> {
        let held = self.dir.join(HELD);
        // Whatever an earlier update set aside and has since stopped.
        let _ = fs::remove_dir_all(&held);
        let Err(first) = fs::remove_dir_all(previous) else {
            return Ok(());
        };
        let mut left = vec![previous.to_path_buf()];
        let mut n = 0;
        while let Some(dir) = left.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    left.push(path);
                } else if fs::remove_file(&path).is_err() {
                    fs::create_dir_all(&held).map_err(io("cannot create", &held))?;
                    n += 1;
                    let aside = held.join(format!(
                        "{}-{n}-{}",
                        std::process::id(),
                        entry.file_name().to_string_lossy()
                    ));
                    fs::rename(&path, &aside).map_err(io("cannot set aside", &path))?;
                }
            }
        }
        // With nothing of it running there anymore, it goes; if it still
        // does not, the first failure is the one to report.
        fs::remove_dir_all(previous).map_err(|_| io("cannot clear", previous)(first))
    }

    /// Puts a staged release in place, keeping what it replaces as the
    /// previous version, `from`. If a step fails, what was done is undone.
    pub fn swap(&self, staged: Staged, from: &str, _lock: &Lock) -> Result<(), InstallError> {
        let previous = self.previous();
        if previous.exists() {
            self.clear_previous(&previous)?;
        }
        fs::create_dir_all(&previous).map_err(io("cannot create", &previous))?;
        let mut record = Previous {
            version: from.to_owned(),
            replaced: vec![],
            added: vec![],
            new_bundle: None,
        };
        for name in &staged.files {
            if self.dir.join(name).exists() {
                record.replaced.push(name.clone());
            } else {
                record.added.push(name.clone());
            }
        }
        // Unix: keep a second name for each old file, then rename the new
        // one over it. The record is written first, so an interrupted swap
        // can always be undone. An app bundle is a folder, which has no
        // second name: it is moved into the previous version below.
        #[cfg(unix)]
        for name in record.replaced.iter().filter(|_| self.bundle.is_none()) {
            let (from, to) = (self.dir.join(name), previous.join(name));
            if fs::hard_link(&from, &to).is_err() {
                fs::copy(&from, &to).map_err(io("cannot keep a copy of", &from))?;
            }
        }
        // A Mac's app waits beside the old one's future place, to trade
        // with it in one step.
        #[cfg(target_os = "macos")]
        if let Some(name) = self.bundle.as_ref().filter(|n| record.replaced.contains(n)) {
            let waiting = previous.join(name);
            fs::rename(staged.dir.join(name), &waiting)
                .map_err(io("cannot move into place", &waiting))?;
            record.new_bundle = Some(identity(&waiting).map_err(io("cannot read", &waiting))?);
        }
        let record_path = previous.join(PREVIOUS_RECORD);
        write_synced(
            &record_path,
            &serde_json::to_vec_pretty(&record).expect("always serializes"),
        )
        .map_err(io("cannot write", &record_path))?;
        let mark = previous.join(SWAPPING);
        write_synced(&mark, b"").map_err(io("cannot write", &mark))?;
        sync_dir(&previous);

        let result = (|| {
            for (moved, name) in staged.files.iter().enumerate() {
                let target = self.dir.join(name);
                #[cfg(target_os = "macos")]
                if record.new_bundle.is_some() {
                    let waiting = previous.join(name);
                    if trade_places(&waiting, &target).map_err(io("cannot swap in", &target))? {
                        die_after(moved + 1);
                        continue;
                    }
                    // A file system with no such step: the two renames.
                    fs::rename(&waiting, staged.dir.join(name))
                        .map_err(io("cannot move back", &waiting))?;
                }
                // Windows: move the old file aside (a running program can
                // be renamed, not overwritten).
                if (cfg!(not(unix)) || self.bundle.is_some()) && record.replaced.contains(name) {
                    fs::rename(&target, previous.join(name))
                        .map_err(io("cannot move aside", &target))?;
                }
                fs::rename(staged.dir.join(name), &target)
                    .map_err(io("cannot put in place", &target))?;
                die_after(moved + 1);
            }
            Ok(())
        })();
        if let Err(e) = result {
            // Put back what was moved; the error is the one to report.
            let _ = self.rollback();
            return Err(e);
        }
        sync_dir(&self.dir);
        fs::remove_file(&mark).map_err(io("cannot clear", &mark))?;
        sync_dir(&previous);
        let _ = fs::remove_dir_all(&staged.dir);
        Ok(())
    }

    /// The version the last update replaced, if it can still be restored.
    pub fn previous_version(&self) -> Option<String> {
        let record: Previous =
            serde_json::from_slice(&fs::read(self.previous().join(PREVIOUS_RECORD)).ok()?).ok()?;
        Some(record.version)
    }

    /// Puts the previous version back, and returns it. Only the version the
    /// last update replaced, and only once.
    pub fn rollback(&self) -> Result<String, InstallError> {
        let previous = self.previous();
        let record_path = previous.join(PREVIOUS_RECORD);
        let record: Previous = match fs::read(&record_path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| InstallError::BadArchive(format!("{}: {e}", record_path.display())))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(InstallError::NoPrevious),
            Err(e) => return Err(io("cannot read", &record_path)(e)),
        };
        let mut aside = 0;
        let mut set_aside = |path: &Path| -> Result<(), InstallError> {
            // Windows: a running program cannot be replaced or deleted, but
            // it can be renamed out of the way. Cleared by the next update.
            aside += 1;
            let to = self
                .staging()
                .join(format!("old-{}-{aside}", std::process::id()));
            fs::create_dir_all(self.staging()).map_err(io("cannot create", &self.staging()))?;
            fs::rename(path, &to).map_err(io("cannot move aside", path))
        };
        for name in &record.replaced {
            let (old, target) = (previous.join(name), self.dir.join(name));
            if !old.exists() {
                // Already put back by an earlier, interrupted attempt, or
                // (Windows) never moved aside.
                continue;
            }
            #[cfg(target_os = "macos")]
            if record.new_bundle.is_some() && target.is_dir() {
                // The new app, still waiting: nothing went in.
                if identity(&old).ok() == record.new_bundle {
                    continue;
                }
                // Back in one step too; the new one leaves with the
                // previous version's folder below.
                if trade_places(&old, &target).map_err(io("cannot put back", &target))? {
                    continue;
                }
            }
            // A folder (an app bundle) cannot be renamed over another.
            if (cfg!(not(unix)) || target.is_dir()) && target.exists() {
                set_aside(&target)?;
            }
            fs::rename(&old, &target).map_err(io("cannot put back", &target))?;
        }
        sync_dir(&self.dir);
        for name in &record.added {
            let target = self.dir.join(name);
            if target.exists() && fs::remove_file(&target).is_err() {
                set_aside(&target)?;
            }
        }
        fs::remove_dir_all(&previous).map_err(io("cannot clear", &previous))?;
        // What was set aside here can go now, unless it still runs
        // (Windows: cleared by the next update).
        if let Ok(entries) = fs::read_dir(self.staging()) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir())
                    && entry.file_name().to_string_lossy().starts_with("old-")
                {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(record.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(dir: &Path) -> Install {
        Install {
            dir: dir.to_owned(),
            appimage: None,
            bundle: None,
            takes_disk_image: false,
        }
    }

    /// A swap stopped after any number of files, its record on disk: the
    /// old programs come back whole, and what it added goes.
    #[test]
    fn a_swap_stopped_part_way_is_undone() {
        let names = ["pace-remote", "pace", "pace-host", "pace-viewer"];
        for moved in 0..=names.len() {
            let dir = tempfile::tempdir().unwrap();
            let here = install(dir.path());
            for name in names {
                fs::write(dir.path().join(name), format!("old {name}")).unwrap();
            }
            let previous = here.previous();
            fs::create_dir_all(&previous).unwrap();
            for name in names {
                if cfg!(unix) {
                    fs::hard_link(dir.path().join(name), previous.join(name)).unwrap();
                }
            }
            let record = Previous {
                version: "1.0.0".into(),
                replaced: names.iter().map(|n| (*n).to_owned()).collect(),
                added: vec!["pace-tailnet".into()],
                new_bundle: None,
            };
            fs::write(
                previous.join(PREVIOUS_RECORD),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
            fs::write(previous.join(SWAPPING), b"").unwrap();
            for name in &names[..moved] {
                let target = dir.path().join(name);
                if cfg!(not(unix)) {
                    fs::rename(&target, previous.join(name)).unwrap();
                }
                let new = dir.path().join("incoming");
                fs::write(&new, format!("new {name}")).unwrap();
                fs::rename(&new, &target).unwrap();
            }
            if moved == names.len() {
                fs::write(dir.path().join("pace-tailnet"), "new").unwrap();
            }

            assert!(here.interrupted());
            assert_eq!(here.undo_interrupted().unwrap().as_deref(), Some("1.0.0"));
            assert!(!here.interrupted());
            for name in names {
                assert_eq!(
                    fs::read_to_string(dir.path().join(name)).unwrap(),
                    format!("old {name}"),
                    "after {moved} files"
                );
            }
            assert!(!dir.path().join("pace-tailnet").exists());
            assert_eq!(here.undo_interrupted().unwrap(), None);
        }
    }

    /// The lock is the system's: it holds against another update, and
    /// nothing of it outlives the process that took it.
    #[test]
    fn the_update_lock_ends_with_its_holder() {
        let dir = tempfile::tempdir().unwrap();
        let here = install(dir.path());
        let held = here.lock().unwrap();
        assert!(matches!(here.lock(), Err(InstallError::Busy(_))));
        drop(held);
        here.lock().unwrap();
    }
}
