//! Files dropped on the viewer's window, saved in this machine's Downloads
//! folder. The name the viewer sends is untrusted
//! (`pace_protocol::share::safe_file_name`): only a plain name directly
//! inside Downloads is ever written, and an existing file is never
//! replaced; a taken name gets " (1)", " (2)" and so on. A dropped folder's
//! files land in folders of the same names inside Downloads, each part as
//! untrusted as a name (`safe_folder`), and a link in the way is refused
//! rather than followed. A file larger
//! than the host's `file-drop-limit`, or one that would leave Downloads'
//! volume with less than [`FREE_FLOOR`] free, is refused before a byte of
//! it is read.

#[cfg(unix)]
use crate::system::remote as service_side;
#[cfg(windows)]
use crate::windows::remote as service_side;
use anyhow::Context;
use pace_network::{quinn, share};
use pace_protocol::share::{Share, numbered_name, safe_file_name, safe_folder};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

/// Application error code for a stream the host stops reading because it
/// refused the file.
const REFUSED: u32 = 1;

/// The largest dropped file taken when the settings do not say, in MiB.
pub const DEFAULT_LIMIT_MIB: u64 = 4096;
/// Free space a dropped file must leave on the Downloads volume.
pub const FREE_FLOOR: u64 = 1 << 30;

/// Bytes for people: `4 GiB`, `750 MiB`, `12 KiB`.
fn amount(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    for (unit, name) in UNITS {
        if bytes >= unit {
            let value = bytes as f64 / unit as f64;
            return if value.fract() < 0.05 || value >= 100.0 {
                format!("{value:.0} {name}")
            } else {
                format!("{value:.1} {name}")
            };
        }
    }
    format!("{bytes} bytes")
}

/// Why a file of `size` bytes is not taken, given the host's per-file
/// `limit` and the Downloads volume's `free` bytes (`None` when the system
/// would not say: then only the limit applies).
pub fn too_big(size: u64, limit: u64, free: Option<u64>) -> Option<String> {
    if size > limit {
        return Some(format!(
            "this file is {}, and this host takes files of up to {} (its file-drop-limit \
             setting)",
            amount(size),
            amount(limit)
        ));
    }
    match free {
        Some(free) if free.saturating_sub(size) < FREE_FLOOR => Some(format!(
            "this host's Downloads folder has {} free, and this file ({}) would leave less than \
             {} there",
            amount(free),
            amount(size),
            amount(FREE_FLOOR)
        )),
        _ => None,
    }
}

/// The folder dropped files go to: `XDG_DOWNLOAD_DIR` when set (Linux),
/// else the user's Downloads folder as the system names it, else
/// `Downloads` in the home folder.
pub fn downloads_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR").map(PathBuf::from)
        && dir.is_absolute()
    {
        return Some(dir);
    }
    dirs::download_dir().or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
}

/// Receives one file whose `File` header said `name` and `size`, and
/// answers with where it was saved or why not. `limit` is the largest file
/// the host takes, in bytes, or `None` when it takes none; a file it will
/// not take is refused unread.
pub async fn receive(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    name: String,
    folder: Vec<String>,
    size: u64,
    limit: Option<u64>,
) {
    let refused = match limit {
        None => Some("this host does not accept files (it runs with --no-file-drop)".to_owned()),
        Some(limit) => {
            // In a service, Downloads is the signed-in user's (Windows)
            // or the owner's (Linux, macOS), and a helper running as that
            // account does the writing.
            if service_side::in_service() {
                return receive_through_helper(send, recv, name, folder, size, limit).await;
            }
            // Asking where Downloads is and how much room it has can
            // wait on a disk, or on a network drive: off this thread.
            let free =
                tokio::task::spawn_blocking(|| downloads_dir().and_then(|dir| free_space_of(&dir)))
                    .await
                    .ok()
                    .flatten();
            too_big(size, limit, free)
        }
    };
    let answer = if let Some(reason) = refused {
        tracing::info!("refused a file from the viewer: {reason}");
        Share::FileRefused { reason }
    } else {
        match save(&mut recv, &name, &folder, size).await {
            Ok(saved) => {
                tracing::info!("saved a file from the viewer as {}", saved.display());
                Share::FileSaved {
                    name: saved
                        .file_name()
                        .map(pace_ssh::names::from_os)
                        .unwrap_or_default(),
                }
            }
            Err(e) => {
                tracing::info!("did not save a file from the viewer: {e:#}");
                Share::FileRefused {
                    reason: format!("{e:#}"),
                }
            }
        }
    };
    if matches!(answer, Share::FileRefused { .. }) {
        let _ = recv.stop(REFUSED.into());
    }
    let _ = share::send(&mut send, &answer).await;
    let _ = send.finish();
    // Let the answer reach the viewer before the stream is dropped.
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), send.stopped()).await;
}

/// Free bytes on the volume `dir` is on. The folder may not exist yet:
/// its volume is its parent's.
pub(crate) fn free_space_of(dir: &Path) -> Option<u64> {
    use pace_ssh::files::local::free_space;
    if dir.exists() {
        free_space(dir)
    } else {
        free_space(dir.parent().unwrap_or(dir))
    }
}

/// `receive` in a service: the same checks and answers, with the file
/// created and written by a helper running as the signed-in user
/// (Windows) or the owner (Linux, macOS). With nobody signed in there, or
/// no helper here, the file is refused, and the viewer told.
async fn receive_through_helper(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    name: String,
    folder: Vec<String>,
    size: u64,
    limit: u64,
) {
    use service_side as remote;
    let saved: anyhow::Result<PathBuf> = async {
        let name = safe_file_name(&name).map_err(|e| anyhow::anyhow!("{e}"))?;
        let folder = safe_folder(&folder).map_err(|e| anyhow::anyhow!("{e}"))?;
        let (helper, free) = tokio::task::spawn_blocking(remote::file_room).await??;
        if let Some(reason) = too_big(size, limit, free) {
            anyhow::bail!(reason);
        }
        let (mut file, path) =
            tokio::task::spawn_blocking(move || helper.create(&name, &folder)).await??;
        let mut left = size;
        while left > 0 {
            let chunk = recv
                .read_chunk(left.min(1 << 20) as usize, true)
                .await
                .context("the viewer stopped sending")?
                .context("the viewer stopped sending before the end of the file")?;
            left -= chunk.bytes.len() as u64;
            // Dropping the file on an error removes what was written.
            file = tokio::task::spawn_blocking(move || {
                file.write(&chunk.bytes)?;
                anyhow::Ok(file)
            })
            .await??;
        }
        if recv
            .read_chunk(1, true)
            .await
            .ok()
            .flatten()
            .is_some_and(|c| !c.bytes.is_empty())
        {
            anyhow::bail!("the viewer sent more than the file's size");
        }
        tokio::task::spawn_blocking(move || file.finish()).await??;
        Ok(path)
    }
    .await;
    let answer = match saved {
        Ok(saved) => {
            tracing::info!("saved a file from the viewer as {}", saved.display());
            Share::FileSaved {
                name: saved
                    .file_name()
                    .map(pace_ssh::names::from_os)
                    .unwrap_or_default(),
            }
        }
        Err(e) => {
            tracing::info!("did not save a file from the viewer: {e:#}");
            let _ = recv.stop(REFUSED.into());
            Share::FileRefused {
                reason: format!("{e:#}"),
            }
        }
    };
    let _ = share::send(&mut send, &answer).await;
    let _ = send.finish();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), send.stopped()).await;
}

async fn save(
    recv: &mut quinn::RecvStream,
    sent: &str,
    folder: &[String],
    size: u64,
) -> anyhow::Result<PathBuf> {
    let name = safe_file_name(sent).map_err(|e| anyhow::anyhow!("{e}"))?;
    let folder = safe_folder(folder).map_err(|e| anyhow::anyhow!("{e}"))?;
    let dir = tokio::task::spawn_blocking(downloads_dir)
        .await?
        .context("this host has no Downloads folder")?;
    let (path, file) = {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || create_unique(&enter(&dir, &folder)?, &name)).await?
    }
    .map_err(|e| {
        // macOS guards Downloads itself: a program the user has not let in
        // gets "Operation not permitted", whatever the folder's own rights.
        let mac_guard = cfg!(target_os = "macos") && e.raw_os_error() == Some(1); // EPERM
        let error = anyhow::Error::from(e).context(format!("cannot write in {}", dir.display()));
        if mac_guard {
            error.context(
                "macOS has not let pace-host into the Downloads folder: on the Mac, allow it \
                 when macOS asks, or turn on Downloads Folder under pace-host in System \
                 Settings, Privacy & Security, Files & Folders",
            )
        } else {
            error
        }
    })?;
    match copy(recv, file, size).await {
        Ok(()) => Ok(path),
        Err(e) => {
            // Nothing half-written is left behind.
            let _ = tokio::fs::remove_file(&path).await;
            Err(e)
        }
    }
}

/// Makes the folder a dropped folder's stream names, when it holds no
/// file to carry it there, and answers as a file is answered.
pub async fn make_folder(
    mut send: quinn::SendStream,
    mut recv: quinn::RecvStream,
    folder: Vec<String>,
    allowed: bool,
) {
    let made: anyhow::Result<PathBuf> = async {
        anyhow::ensure!(
            allowed,
            "this host does not accept files (it runs with --no-file-drop)"
        );
        let folder = safe_folder(&folder).map_err(|e| anyhow::anyhow!("{e}"))?;
        anyhow::ensure!(!folder.is_empty(), "the folder has no name");
        tokio::task::spawn_blocking(move || {
            if service_side::in_service() {
                let (room, _) = service_side::file_room()?;
                room.make_folder(&folder)
            } else {
                make_in_downloads(&folder)
            }
        })
        .await?
    }
    .await;
    let answer = match made {
        Ok(path) => Share::FileSaved {
            name: path
                .file_name()
                .map(pace_ssh::names::from_os)
                .unwrap_or_default(),
        },
        Err(e) => {
            tracing::info!("did not make a folder from the viewer: {e:#}");
            let _ = recv.stop(REFUSED.into());
            Share::FileRefused {
                reason: format!("{e:#}"),
            }
        }
    };
    let _ = share::send(&mut send, &answer).await;
    let _ = send.finish();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), send.stopped()).await;
}

/// `folder` (already `safe_folder`) inside `dir`, each level made or
/// already a folder. A link at any level is refused, never followed, so
/// what is written stays inside `dir`.
pub(crate) fn enter(dir: &Path, folder: &[String]) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let mut at = dir.to_path_buf();
    for part in folder {
        at.push(pace_ssh::names::to_os(part));
        match fs::create_dir(&at) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&at)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{} is not a folder here", at.display()),
            ));
        }
    }
    Ok(at)
}

/// Makes `folder` (as the viewer sent it) inside Downloads.
pub(crate) fn make_in_downloads(folder: &[String]) -> anyhow::Result<PathBuf> {
    let dir = downloads_dir().context("this host has no Downloads folder")?;
    let folder = safe_folder(folder).map_err(|e| anyhow::anyhow!("{e}"))?;
    enter(&dir, &folder).with_context(|| format!("cannot write in {}", dir.display()))
}

/// Creates `name` in `folder` inside Downloads, both as the viewer sent
/// them: what a helper does for a service.
pub(crate) fn create_in_downloads(
    name: &str,
    folder: &[String],
) -> anyhow::Result<(PathBuf, fs::File)> {
    let dir = downloads_dir().context("this host has no Downloads folder")?;
    let name = safe_file_name(name).map_err(|e| anyhow::anyhow!("{e}"))?;
    let folder = safe_folder(folder).map_err(|e| anyhow::anyhow!("{e}"))?;
    enter(&dir, &folder)
        .and_then(|inside| create_unique(&inside, &name))
        .with_context(|| format!("cannot write in {}", dir.display()))
}

/// Creates `name` in `dir`, or the first numbered name that is free. The
/// file is created only if it does not exist, so nothing is replaced, a
/// race with another program included, and a link planted at the name is
/// not followed.
pub(crate) fn create_unique(dir: &Path, name: &str) -> io::Result<(PathBuf, fs::File)> {
    fs::create_dir_all(dir)?;
    for n in 0..10_000 {
        let candidate = if n == 0 {
            name.to_owned()
        } else {
            numbered_name(name, n)
        };
        // A name that was not UTF-8 on the viewer arrives as the text that
        // stands for its bytes (`pace_ssh::names`).
        let path = dir.join(pace_ssh::names::to_os(&candidate));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                // From another computer: the system warns before it is
                // opened, on those that have such a mark.
                if let Err(e) = pace_ssh::mark::from_another_computer(&path) {
                    tracing::debug!("could not mark a dropped file as from elsewhere: {e}");
                }
                return Ok((path, file));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("{name} and 10,000 numbered names after it are taken"),
    ))
}

async fn copy(recv: &mut quinn::RecvStream, file: fs::File, size: u64) -> anyhow::Result<()> {
    let mut out = tokio::io::BufWriter::with_capacity(1 << 20, tokio::fs::File::from_std(file));
    let mut left = size;
    while left > 0 {
        let chunk = recv
            .read_chunk(left.min(1 << 20) as usize, true)
            .await
            .context("the viewer stopped sending")?
            .context("the viewer stopped sending before the end of the file")?;
        left -= chunk.bytes.len() as u64;
        out.write_all(&chunk.bytes)
            .await
            .context("cannot write the file")?;
    }
    // Anything after the announced size is a broken sender.
    if recv
        .read_chunk(1, true)
        .await
        .ok()
        .flatten()
        .is_some_and(|c| !c.bytes.is_empty())
    {
        anyhow::bail!("the viewer sent more than the file's size");
    }
    out.flush().await.context("cannot write the file")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_dropped_files_are_taken() {
        const GIB: u64 = 1 << 30;
        let limit = 4 * GIB;
        assert_eq!(too_big(GIB, limit, Some(100 * GIB)), None);
        assert_eq!(too_big(limit, limit, None), None);
        let over = too_big(limit + 1, limit, Some(100 * GIB)).unwrap();
        assert!(over.contains("file-drop-limit"), "{over}");
        // Leaving less than a GiB free is refused; leaving exactly one is not.
        assert!(too_big(2 * GIB, limit, Some(3 * GIB - 1)).is_some());
        assert_eq!(too_big(2 * GIB, limit, Some(3 * GIB)), None);
        assert!(too_big(10, limit, Some(GIB / 2)).is_some());
    }
}
