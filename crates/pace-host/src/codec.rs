//! Cisco's OpenH264: which library the host may load, and `pace share
//! openh264`, which fetches Cisco's from Cisco, takes it away again, and
//! says what is here.
//!
//! The host encodes in software with OpenH264, and only ever with a
//! binary Cisco distributed: that is what carries Cisco's H.264 patent
//! license, and only when the person's machine downloads it from Cisco,
//! separately from the program that uses it. So no package or installer
//! of Pace Remote holds it, and a library built from source (Debian's
//! `libopenh264-8`, Arch's `openh264`, Homebrew's) is never loaded.
//!
//! A library is admitted on one of two grounds, and refused otherwise:
//!
//! - **It is, byte for byte, a file Cisco publishes** (its SHA-256 is
//!   compiled in here). That covers the copy `openh264 install` fetched,
//!   and the one Debian's and Ubuntu's `libopenh264-cisco8` package
//!   downloads from Cisco, wherever it lies.
//! - **It was installed by one of the packages Cisco serves** (Linux
//!   only): Fedora's `openh264` and openSUSE's `libopenh264-8` are built
//!   and signed by the distribution and handed out only from Cisco's
//!   servers, so their bytes change with every rebuild and no hash can
//!   name them. The system's RPM database says which package put the file
//!   there, who built it, that it is signed, and that the file is still
//!   the one the package installed.
//!
//! This guards against using a library by accident, not against someone
//! who means to deceive it: a person who can write the RPM database can
//! write anything.
//!
//! Where the fetched copy goes: beside the programs on Windows, and in
//! `lib/` under the user's own Pace Remote folder elsewhere, where no
//! administrator is needed. It is tried before the system's.

use anyhow::{Context, bail};
pub use pace_openh264::Origin;
use pace_openh264::{LIMIT, examine, sha256};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

/// The text Cisco's license asks for wherever a person can turn the
/// binary on or off.
pub const NOTICE: &str = "OpenH264 Video Codec provided by Cisco Systems, Inc.";

const VERSION: &str = "2.6.0";
const BASE_URL: &str = "https://ciscobinary.openh264.org";

#[derive(Debug, clap::Subcommand)]
pub enum CodecCommand {
    /// Download OpenH264 from Cisco and check that it is Cisco's file.
    Install,
    /// Delete the downloaded copy. Without another copy the host accepts
    /// (a distribution's package Cisco serves), it encodes only on a GPU.
    Remove,
    /// Say which OpenH264 libraries are on this computer, and which one
    /// the host encodes with.
    Status,
}

/// One of Cisco's binaries: its file name, and the SHA-256 of the file as
/// Cisco serves it (`.bz2`) and as it unpacks.
struct Binary {
    file: &'static str,
    packed: &'static str,
    unpacked: &'static str,
}

/// Cisco's binary for this platform, hashed on 2026-11-19 from
/// ciscobinary.openh264.org.
const BINARY: Option<Binary> = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Binary {
        file: "libopenh264-2.6.0-linux64.8.so",
        packed: "27ab53323c110b76214c1c72222f459d17febbcd1e252136cadc292b0308d75b",
        unpacked: "2f0cde7c6a6abcf5cae76942894ea42897fa677bce4ed6c91a24dd1b041d5f04",
    })
} else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
    Some(Binary {
        file: "libopenh264-2.6.0-linux-arm64.8.so",
        packed: "a78aea7970150f46bcd3bb7994c9e6dd90bd7a9ea785920f5a73f6964e3fcda7",
        unpacked: "12e7b33623667cdab0e575170c147b1b36eadb77d0d2aa7ceb5afd3e58902140",
    })
} else if cfg!(all(windows, target_arch = "x86_64")) {
    Some(Binary {
        file: "openh264-2.6.0-win64.dll",
        packed: "dab5f2a872777f9a58b69bfa9fbcf20d9f82f2d6ec91383fd70bff49bd34ac9f",
        unpacked: "2076cb5675ec6c1a4c70e7a2a322552f547b6eeed649d6dfcd9e02a543b24691",
    })
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some(Binary {
        file: "libopenh264-2.6.0-mac-arm64.dylib",
        packed: "6db362ee5abdab572311aeadb96d3f44b0617d9a4a4b9f4db4cb5ac4d968da71",
        unpacked: "052e98bfcf7a9167d22f3bbb3f5988ef79065591f36af8b52924b22b13624551",
    })
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    Some(Binary {
        file: "libopenh264-2.6.0-mac-x64.dylib",
        packed: "38b2ed6d1d45b6a3e408c734173f2d67ab44a10d0e154ff3489b89877cd60e7e",
        unpacked: "e3dc8bc01fe69363f61fd3c02fd27798537a585eadd38cd808f303d1ee505a19",
    })
} else {
    None
};

/// The file name Cisco's library is kept under on this platform.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn library_file() -> Option<&'static str> {
    BINARY.map(|binary| binary.file)
}

/// A library the host may load.
#[derive(Debug, Clone)]
pub struct Library {
    pub path: PathBuf,
    pub origin: Origin,
    /// The copy `openh264 install` fetched, as against the system's.
    pub own: bool,
}

impl Library {
    /// The library in words, for `doctor` and `openh264 status`. Never
    /// the path of the user's own folder: a viewer may read this.
    pub fn describe(&self) -> String {
        match (&self.origin, self.own) {
            (Origin::Cisco(_), true) => "Cisco's binary, downloaded by Pace Remote".to_owned(),
            (Origin::Cisco(_), false) => {
                format!("Cisco's binary, {}", self.path.display())
            }
            (
                Origin::Served {
                    distribution,
                    package,
                },
                _,
            ) => format!("{distribution}'s package {package}, served by Cisco"),
        }
    }

    /// What an error calls it.
    pub fn name(&self) -> String {
        if self.own {
            "the downloaded OpenH264 library".to_owned()
        } else {
            self.path.display().to_string()
        }
    }
}

/// What was found on this computer: the libraries the host may load,
/// best first, and each one it may not, with the reason.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub admitted: Vec<Library>,
    pub refused: Vec<(PathBuf, String)>,
}

impl Found {
    /// Why no library was used, in one sentence without its period.
    /// `unusable` are admitted libraries that would not open, each with
    /// its reason.
    pub fn why_none(&self, unusable: &[String]) -> String {
        if !unusable.is_empty() {
            return unusable.join("; ");
        }
        match self.refused.first() {
            Some((path, why)) => format!(
                "{} is here but not used: {why}, and Cisco's H.264 patent license covers \
                 only a binary Cisco itself distributes",
                path.display()
            ),
            None => "no OpenH264 library is installed".to_owned(),
        }
    }
}

/// Every place an OpenH264 library is looked for: the copy `openh264
/// install` fetched, then the system's. Nothing is found by name through
/// the loader's own search (`LD_LIBRARY_PATH`, the current directory).
fn candidates() -> Vec<(PathBuf, bool)> {
    let mut out = Vec::new();
    if cfg!(windows) {
        // Beside the programs: the fetched file.
        if let (Some(folder), Some(binary)) = (
            std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(Path::to_owned)),
            BINARY,
        ) {
            out.push((folder.join(binary.file), true));
        }
        return out;
    }
    // A system service's own copy, in its own folder: it cannot read the
    // one in its owner's home, and must not load a file a home folder's
    // owner could change in any case.
    #[cfg(unix)]
    if let (true, Some(lib), Some(binary)) = (crate::system::in_service(), service_lib(), BINARY) {
        out.push((lib.join(binary.file), true));
    }
    // Read without the stand-in guard: looking for a library changes
    // nothing of anyone's.
    if let (Some(data), Some(binary)) = (dirs::data_local_dir(), BINARY) {
        out.push((data.join("pace-remote/lib").join(binary.file), true));
    }
    let system: &[&str] = if cfg!(target_os = "macos") {
        // Homebrew builds its own, which is refused; it is looked at so
        // that the refusal can say so.
        &[
            "/opt/homebrew/lib/libopenh264.8.dylib",
            "/usr/local/lib/libopenh264.8.dylib",
        ]
    } else if cfg!(target_arch = "aarch64") {
        &[
            "/usr/lib64/libopenh264.so.8",
            "/usr/lib/aarch64-linux-gnu/libopenh264.so.8",
            "/usr/lib/libopenh264.so.8",
            "/usr/local/lib64/libopenh264.so.8",
            "/usr/local/lib/libopenh264.so.8",
        ]
    } else {
        &[
            "/usr/lib64/libopenh264.so.8",
            "/usr/lib/x86_64-linux-gnu/libopenh264.so.8",
            "/usr/lib/libopenh264.so.8",
            "/usr/local/lib64/libopenh264.so.8",
            "/usr/local/lib/libopenh264.so.8",
        ]
    };
    out.extend(system.iter().map(|path| (PathBuf::from(path), false)));
    out
}

/// What says a file has not changed since it was decided: its size and
/// modification time, and on Unix also which file it is (device and
/// inode) and its status-change time, which only the kernel sets: a
/// file's owner can put back its old modification time, not that.
type Stamp = (u64, Option<SystemTime>, [i64; 4]);

fn stamp(meta: &std::fs::Metadata) -> Stamp {
    #[cfg(unix)]
    let more = {
        use std::os::unix::fs::MetadataExt;
        [
            meta.dev() as i64,
            meta.ino() as i64,
            meta.ctime(),
            meta.ctime_nsec(),
        ]
    };
    #[cfg(not(unix))]
    let more = [0; 4];
    (meta.len(), meta.modified().ok(), more)
}

/// A verdict already reached, for a file that has not changed since.
type Verdict = (PathBuf, Stamp, Result<Origin, String>);

/// Whether a system service may load `path` (canonical): only from where
/// no other account can change the file between its check and its
/// loading. On Linux and macOS the file and every folder above it belong
/// to root or to the service's own account, and nobody else may write
/// them (Homebrew's folders, which belong to whoever installed it, are
/// left out). On Windows it lies in the protected folder the service
/// runs from. Anything else, a host that is not a service, may load.
pub fn kept_from_others(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    if crate::system::in_service() {
        return only_root_and(crate::system::my_uid(), path);
    }
    #[cfg(windows)]
    if crate::windows::remote::in_service() {
        let protected = std::fs::canonicalize(crate::windows::winservice::program_dir())
            .map_err(|e| format!("the service's folder cannot be found: {e}"))?;
        if path.parent() != Some(protected.as_path()) {
            return Err(format!(
                "the system service loads only what lies in its own folder, {}",
                protected.display()
            ));
        }
    }
    let _ = path;
    Ok(())
}

/// Whether `path` and every folder above it belong to root or to `me`,
/// and can be written by no one else (a group may write only when it is
/// root's).
#[cfg(unix)]
fn only_root_and(me: u32, path: &Path) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    for part in path.ancestors() {
        let meta = std::fs::metadata(part).map_err(|e| format!("{}: {e}", part.display()))?;
        if meta.uid() != 0 && meta.uid() != me {
            return Err(format!(
                "the system service loads nothing another account could change, and {} \
                 belongs to user {}",
                part.display(),
                meta.uid()
            ));
        }
        if meta.mode() & 0o002 != 0 || (meta.mode() & 0o020 != 0 && meta.gid() != 0) {
            return Err(format!(
                "the system service loads nothing another account could change, and {} can be \
                 written by others",
                part.display()
            ));
        }
    }
    Ok(())
}

/// Looks at every candidate and decides each. A file is hashed, and the
/// package manager asked, once for as long as it stays the same file
/// (`Stamp`), so opening an encoder again costs a few `stat` calls. A
/// system service also looks again, each time, at who could change it.
pub fn find() -> Found {
    static KNOWN: Mutex<Vec<Verdict>> = Mutex::new(Vec::new());
    let mut found = Found::default();
    let mut seen = Vec::new();
    for (path, own) in candidates() {
        // The file itself, behind any links (libopenh264.so.8 is one).
        let Ok(real) = std::fs::canonicalize(&path) else {
            continue;
        };
        let Ok(meta) = std::fs::metadata(&real) else {
            continue;
        };
        if !meta.is_file() || seen.contains(&real) {
            continue;
        }
        seen.push(real.clone());
        if let Err(why) = kept_from_others(&real) {
            found.refused.push((path, why));
            continue;
        }
        let stamp = stamp(&meta);
        let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let verdict = match known.iter().find(|(p, at, _)| *p == real && *at == stamp) {
            Some((.., verdict)) => verdict.clone(),
            None => {
                let verdict = examine(&real);
                known.retain(|(p, ..)| *p != real);
                known.push((real.clone(), stamp, verdict.clone()));
                verdict
            }
        };
        drop(known);
        match verdict {
            Ok(origin) => found.admitted.push(Library {
                path: real,
                origin,
                own,
            }),
            Err(why) => found.refused.push((path, why)),
        }
    }
    found
}

/// The system's own package of Cisco's binary, where there is one: what
/// to run, and what it is.
fn system_package() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let release = std::fs::read_to_string("/etc/os-release").ok()?;
    let ids: Vec<&str> = release
        .lines()
        .filter_map(|line| {
            line.strip_prefix("ID=")
                .or_else(|| line.strip_prefix("ID_LIKE="))
        })
        .flat_map(|value| value.trim_matches('"').split_whitespace())
        .collect();
    let is = |id: &str| ids.contains(&id);
    if is("fedora") {
        Some("`sudo dnf install openh264`, Fedora's package of it, which Cisco serves")
    } else if is("debian") || is("ubuntu") {
        Some(
            "`sudo apt install libopenh264-cisco8`, the system's package that downloads the \
             same file from Cisco and takes the place of libopenh264-8 (on Debian it is in \
             the contrib component)",
        )
    } else if is("suse") || is("opensuse") {
        Some("`sudo zypper install libopenh264-8`, openSUSE's package of it, which Cisco serves")
    } else {
        None
    }
}

/// The one action that gets a software encoder: what to run, and what it
/// does. Sentences.
pub fn how_to_get() -> String {
    if cfg!(windows) {
        "Run `pace share openh264 install` from a command prompt opened with Run as \
         administrator (in the app: Get OpenH264 From Cisco, under This Computer). It \
         downloads Cisco's OpenH264 2.6 from Cisco, checks it, and puts it beside \
         pace-host.exe. The installer does this unless you turned it off."
            .to_owned()
    } else {
        // A system service keeps its own copy, which takes an
        // administrator to put there.
        #[cfg(unix)]
        if crate::system::installed().is_some() {
            return "Run `sudo pace share openh264 install` (in the app: Get OpenH264 From \
                    Cisco, under This Computer, which asks for an administrator's password). \
                    It downloads Cisco's OpenH264 2.6 from Cisco, checks it, and keeps it in \
                    the system service's own folder."
                .to_owned();
        }
        "Run `pace share openh264 install` (in the app: Get OpenH264 From Cisco, under This \
         Computer). It downloads Cisco's OpenH264 2.6 from Cisco, checks it, and keeps it in \
         your own Pace Remote folder: no root, and nothing of the system's changes."
            .to_owned()
    }
}

/// The other ways to a software encoder on this system, if any. A
/// sentence.
pub fn other_ways() -> Option<String> {
    system_package().map(|package| format!("Or {package}."))
}

/// Where a system service keeps its own copy of the library, when this
/// computer's host is one.
#[cfg(unix)]
fn service_lib() -> Option<PathBuf> {
    crate::system::installed().map(|_| crate::system::Places::system().state().join("lib"))
}

/// Whether this process runs as the system service's own account (on a
/// Mac that is root).
#[cfg(unix)]
fn the_service_account() -> bool {
    crate::system::installed().is_some()
        && crate::system::install::service_uid() == Some(crate::system::my_uid())
}

/// The folder the library is kept in. On Windows the programs' own; with
/// the stand-in guard on, only a stand-in machine's folder; for a system
/// service's own account, the service's.
fn folder() -> anyhow::Result<PathBuf> {
    if cfg!(windows) {
        let exe = std::env::current_exe().context("can't find this program's own path")?;
        return Ok(exe
            .parent()
            .context("this program has no folder")?
            .to_owned());
    }
    #[cfg(unix)]
    if let (true, Some(lib)) = (the_service_account(), service_lib()) {
        return Ok(lib);
    }
    Ok(pace_network::standin::data_root()?.join("lib"))
}

/// Whether this account has a downloaded copy of the library in its
/// folder, which it can remove.
pub fn downloaded() -> bool {
    BINARY.is_some_and(|binary| folder().is_ok_and(|f| f.join(binary.file).is_file()))
}

/// This account's own copy of the library, if it has one and it is the
/// file Cisco published: what a system service's install takes over from
/// its owner, so that a computer that could encode before still can.
#[cfg(unix)]
pub fn own_copy() -> Option<Vec<u8>> {
    let binary = BINARY?;
    let bytes = std::fs::read(folder().ok()?.join(binary.file)).ok()?;
    (sha256(&bytes) == binary.unpacked).then_some(bytes)
}

/// The name a copy of the library is kept under, if `bytes` are the file
/// Cisco published and nothing else: whatever account handed them over.
#[cfg(unix)]
pub fn name_of_ciscos(bytes: &[u8]) -> Option<&'static str> {
    let binary = BINARY?;
    (bytes.len() as u64 <= LIMIT && sha256(bytes) == binary.unpacked).then_some(binary.file)
}

/// The most a copy of the library is.
#[cfg(unix)]
pub const MOST: u64 = LIMIT;

fn unpack(packed: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    bzip2_rs::DecoderReader::new(packed)
        .take(LIMIT + 1)
        .read_to_end(&mut out)
        .context("the download isn't a bzip2 file")?;
    if out.len() as u64 > LIMIT {
        bail!("the download unpacks to more than {LIMIT} bytes");
    }
    Ok(out)
}

/// The library inside a download, if the download is the file Cisco
/// published and unpacks to the library Cisco published. Nothing else is
/// ever written to disk or loaded.
fn accept(binary: &Binary, packed: &[u8]) -> anyhow::Result<Vec<u8>> {
    if sha256(packed) != binary.packed {
        bail!(
            "refused the download: it isn't the file Cisco published as OpenH264 {VERSION} (its \
             SHA-256 is {}, not {}). Nothing was installed",
            sha256(packed),
            binary.packed
        );
    }
    let library = unpack(packed)?;
    if sha256(&library) != binary.unpacked {
        bail!(
            "refused the download: it doesn't unpack to Cisco's OpenH264 {VERSION} library. \
             Nothing was installed"
        );
    }
    Ok(library)
}

fn install(binary: &Binary, folder: &Path) -> anyhow::Result<()> {
    let target = folder.join(binary.file);
    if std::fs::read(&target).is_ok_and(|bytes| sha256(&bytes) == binary.unpacked) {
        println!("Already here: {}", target.display());
        return Ok(());
    }
    let url = format!("{BASE_URL}/{}.bz2", binary.file);
    println!("Downloading {url}");
    let packed = pace_update::fetch::get(&url, LIMIT)?;
    let library = accept(binary, &packed)?;
    let hint = if cfg!(windows) {
        " (the programs' folder needs an administrator: run this from a command prompt opened \
         with Run as administrator)"
    } else {
        ""
    };
    std::fs::create_dir_all(folder)
        .with_context(|| format!("can't create {}{hint}", folder.display()))?;
    // Written under another name and renamed, so a host starting now never
    // loads half a library.
    let part = folder.join(format!("{}.part", binary.file));
    std::fs::write(&part, &library)
        .with_context(|| format!("can't write {}{hint}", part.display()))?;
    std::fs::rename(&part, &target)
        .with_context(|| format!("can't put {} in place", target.display()))?;
    println!(
        "Installed Cisco's OpenH264 {VERSION} as {}. A running host uses it from its next \
         session; `pace doctor` shows the Software Encoder line.",
        target.display()
    );
    Ok(())
}

pub fn command(command: CodecCommand) -> anyhow::Result<()> {
    println!("{NOTICE}");
    let Some(binary) = BINARY else {
        bail!(
            "Cisco publishes no OpenH264 {VERSION} binary for this platform ({})",
            pace_update::platform()
        );
    };
    if let CodecCommand::Status = command {
        // Works with no folder of this person's to look in (a package's
        // install script): what the system has is still said.
        status(&binary, folder().ok().as_deref());
        return Ok(());
    }
    // A system service reads only its own copy. On Linux root gets it as
    // the service's account, which owns that folder: root writes nothing
    // into a folder another account could have put a link in.
    #[cfg(target_os = "linux")]
    if crate::system::installed().is_some() && crate::system::my_uid() == 0 {
        let what = match command {
            CodecCommand::Install => "install",
            CodecCommand::Remove => "remove",
            CodecCommand::Status => unreachable!("handled above"),
        };
        let done = crate::system::install::as_the_service(&["openh264", what])?;
        if !done.success() {
            bail!("the system service's own account couldn't {what} it");
        }
        return Ok(());
    }
    let folder = folder()?;
    let target = folder.join(binary.file);
    #[cfg(unix)]
    let beside_service = crate::system::installed().is_some() && !the_service_account();
    #[cfg(not(unix))]
    let beside_service = false;
    match command {
        CodecCommand::Install => {
            println!(
                "Cisco's binary carries Cisco's H.264 patent license when your computer \
                 downloads it from Cisco, as it does now; its terms are in \
                 THIRD_PARTY_NOTICES.md and at https://www.openh264.org/BINARY_LICENSE.txt. \
                 To stop using it: pace share openh264 remove"
            );
            install(&binary, &folder)?;
            if beside_service {
                println!(
                    "This computer's host is a system service, which cannot read your folder \
                     and keeps a copy of its own: `sudo pace share openh264 install` gets it \
                     one. `pace share` says which encoder it uses."
                );
            }
            Ok(())
        }
        CodecCommand::Remove => match std::fs::remove_file(&target) {
            Ok(()) => {
                println!(
                    "Removed {}. The host no longer uses that copy; to download it again: \
                     pace share openh264 install",
                    target.display()
                );
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                println!("Not installed: there is no {}", target.display());
                Ok(())
            }
            Err(e) => Err(e).with_context(|| format!("can't remove {}", target.display())),
        },
        CodecCommand::Status => unreachable!("handled above"),
    }
}

/// `openh264 status`: the downloaded copy, then what the host does with
/// every library on this computer, and why.
fn status(binary: &Binary, folder: Option<&Path>) {
    if let Some(target) = folder.map(|f| f.join(binary.file)) {
        match std::fs::read(&target) {
            Ok(bytes) if sha256(&bytes) == binary.unpacked => {
                println!("Downloaded: {} (Cisco's {VERSION})", target.display());
            }
            Ok(_) => println!(
                "{} isn't the file Cisco published as {VERSION}: run `pace share openh264 \
                 install` to replace it",
                target.display()
            ),
            Err(_) => println!("Not downloaded: there is no {}", target.display()),
        }
    }
    let found = find();
    for library in found.admitted.iter().filter(|l| !l.own) {
        println!("Admitted: {}", library.describe());
    }
    for (path, why) in &found.refused {
        println!("Refused: {}: {why}", path.display());
    }
    match found.admitted.first() {
        Some(library) => println!("The host encodes with {}.", library.describe()),
        None => {
            println!(
                "The host has no software encoder: {}. {}",
                found.why_none(&[]),
                how_to_get()
            );
            if let Some(other) = other_ways() {
                println!("{other}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "hello\n", packed by bzip2.
    const HELLO: &[u8] = &[
        0x42, 0x5a, 0x68, 0x39, 0x31, 0x41, 0x59, 0x26, 0x53, 0x59, 0xc1, 0xc0, 0x80, 0xe2, 0x00,
        0x00, 0x01, 0x41, 0x00, 0x00, 0x10, 0x02, 0x44, 0xa0, 0x00, 0x30, 0xcd, 0x00, 0xc3, 0x46,
        0x29, 0x97, 0x17, 0x72, 0x45, 0x38, 0x50, 0x90, 0xc1, 0xc0, 0x80, 0xe2,
    ];

    /// What is loaded into the host is decided by the hashes compiled in:
    /// a file that is not Cisco's is refused, whether the download itself
    /// differs or only what it unpacks to.
    #[test]
    fn only_ciscos_file_is_accepted() {
        assert_eq!(unpack(HELLO).expect("a bzip2 file unpacks"), b"hello\n");
        let cisco = BINARY.expect("the platforms the tests run on have a binary");
        assert!(accept(&cisco, HELLO).is_err(), "another download");
        let packed_matches = Binary {
            packed: Box::leak(sha256(HELLO).into_boxed_str()),
            ..cisco
        };
        assert!(
            accept(&packed_matches, HELLO).is_err(),
            "the right download, unpacking to another library"
        );
        let both = Binary {
            unpacked: Box::leak(sha256(b"hello\n").into_boxed_str()),
            ..packed_matches
        };
        assert_eq!(accept(&both, HELLO).expect("both hashes match"), b"hello\n");
    }

    /// A system service loads a library only from where no other account
    /// could swap it after it was checked: a folder of another account's
    /// (Homebrew's, a home folder) is refused, as is one anyone may write.
    #[cfg(unix)]
    #[test]
    fn a_service_loads_only_what_others_cannot_change() {
        use std::os::unix::fs::PermissionsExt;
        let mine = crate::system::my_uid();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("codec-owners-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let file = dir.join("libopenh264.so.8");
        std::fs::write(&file, b"library").expect("a file");
        let file = std::fs::canonicalize(&file).expect("its real path");
        // Another account's folder (Homebrew's, a home folder) is refused.
        if mine != 0 {
            assert!(only_root_and(mine.wrapping_add(1), &file).is_err());
        }
        // A folder anyone may write is refused, even the service's own.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).expect("mode");
        assert!(only_root_and(mine, &file).is_err());
        // Root's own folders are trusted by any service account.
        assert!(only_root_and(mine.wrapping_add(1), Path::new("/usr")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the program fetches is a file the shared rule admits.
    #[test]
    fn what_is_fetched_is_admitted() {
        let fetched = BINARY.expect("the platforms the tests run on have a binary");
        assert!(pace_openh264::is_published(fetched.unpacked));
    }
}
