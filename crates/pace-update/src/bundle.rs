//! The Mac app: `Pace Remote.app`, which holds the four programs in
//! `Contents/MacOS` and is replaced whole by the one in a release's disk
//! image.
//!
//! What makes the new bundle trusted is what makes every update trusted:
//! the disk image matched the size and SHA-256 of a manifest signed by a
//! key compiled into the running program (`crate::decide`,
//! `crate::Artifact::check`), before anything here opens it. Then the app
//! inside must be whole: the programs there, the same bundle identifier,
//! and a code signature that verifies. When the running app is signed with
//! a certificate (a Developer ID), the new one must also meet its
//! designated requirement, so only the same signer can replace it, as
//! for a release build, which is signed with the project's Developer ID.
//! A build from source, signed ad hoc, has no signer to compare: the
//! manifest's signature is all there is.

use crate::install::InstallError;
#[cfg(target_os = "macos")]
use crate::install::{PROGRAMS, program_file};
use std::path::{Path, PathBuf};

/// The app's bundle identifier (`packaging/macos/Info.plist`).
pub const IDENTIFIER: &str = "com.paceremote.pace-remote";

/// Whether a download is a disk image: a UDIF image ends with a 512-byte
/// trailer that starts with `koly`.
pub fn is_disk_image(bytes: &[u8]) -> bool {
    bytes.len() >= 512 && &bytes[bytes.len() - 512..bytes.len() - 508] == b"koly"
}

/// The folder an app bundle is in and the bundle's name, when `exe`
/// (canonical) is one of the programs in its `Contents/MacOS`, or in the
/// `Contents/MacOS` of a helper app in its `Contents/Helpers` (where the
/// host runs from: packaging/macos.sh). A helper is always the app it is
/// inside, so an update replaces that whole app.
pub fn of_program(exe: &Path) -> Option<(PathBuf, String)> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let (folder, name) = app_of(exe)?;
    let helpers = folder.as_path();
    if helpers.file_name().is_some_and(|n| n == "Helpers")
        && let Some(contents) = helpers.parent()
        && contents.file_name().is_some_and(|n| n == "Contents")
        && let Some(outer) = contents.parent()
        && let Some(outer_name) = outer.file_name().and_then(|n| n.to_str())
        && outer_name.ends_with(".app")
    {
        return Some((outer.parent()?.to_owned(), outer_name.to_owned()));
    }
    Some((folder, name))
}

/// The bundle whose `Contents/MacOS` holds `exe`: its folder and name.
fn app_of(exe: &Path) -> Option<(PathBuf, String)> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let name = bundle.file_name()?.to_str()?;
    if macos.file_name()? != "MacOS"
        || contents.file_name()? != "Contents"
        || !name.ends_with(".app")
    {
        return None;
    }
    Some((bundle.parent()?.to_owned(), name.to_owned()))
}

/// Takes the app out of a checked disk image into `to`, and checks it can
/// replace `running`. `work` is the staging folder, on the same volume.
#[cfg(target_os = "macos")]
pub fn stage(image: &[u8], running: &Path, work: &Path, to: &Path) -> Result<(), InstallError> {
    take_out(image, work, to)?;
    whole(to)?;
    same_signer(running, to, true)
}

/// Takes the programs named `names` out of the app in a checked disk image
/// into the folder `to`, each checked against the program of that name in
/// `running`: for a folder of programs that is not an app, the copy a Mac's
/// system service runs from.
#[cfg(target_os = "macos")]
pub fn stage_programs(
    image: &[u8],
    running: &Path,
    names: &[String],
    work: &Path,
    to: &Path,
) -> Result<(), InstallError> {
    use std::fs;
    let app = work.join("from-image.app");
    let result = (|| {
        take_out(image, work, &app)?;
        whole(&app)?;
        for name in names {
            let new = app.join("Contents/MacOS").join(name);
            if !new.is_file() {
                return Err(InstallError::MissingProgram(name.clone()));
            }
            same_signer(&running.join(name), &new, false)?;
            let out = to.join(name);
            fs::copy(&new, &out).map_err(|source| InstallError::Io {
                what: "cannot write",
                path: out.clone(),
                source,
            })?;
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&app);
    result
}

/// Copies the one app in a disk image to `to`.
#[cfg(target_os = "macos")]
fn take_out(image: &[u8], work: &Path, to: &Path) -> Result<(), InstallError> {
    use std::{fs, process::Command};
    let bad = |why: String| InstallError::BadArchive(why);
    if !is_disk_image(image) {
        return Err(bad(
            "it is not a disk image, and this copy is the Mac app, which a disk image replaces"
                .into(),
        ));
    }
    let file = work.join("release.dmg");
    fs::write(&file, image).map_err(|source| InstallError::Io {
        what: "cannot write",
        path: file.clone(),
        source,
    })?;
    let mount = work.join("image");
    let _ = Command::new("hdiutil")
        .args(["detach", "-force", "-quiet"])
        .arg(&mount)
        .status();
    let _ = fs::remove_dir_all(&mount);
    fs::create_dir_all(&mount).map_err(|source| InstallError::Io {
        what: "cannot create",
        path: mount.clone(),
        source,
    })?;
    run(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-quiet",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(&file))
    .map_err(|e| bad(format!("the disk image does not open: {e}")))?;
    // Detached whatever happens next.
    struct Detach<'a>(&'a Path);
    impl Drop for Detach<'_> {
        fn drop(&mut self) {
            let _ = std::process::Command::new("hdiutil")
                .args(["detach", "-force", "-quiet"])
                .arg(self.0)
                .status();
        }
    }
    let detach = Detach(&mount);
    let apps: Vec<PathBuf> = fs::read_dir(&mount)
        .map_err(|e| bad(format!("the disk image cannot be read: {e}")))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "app")
                && fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
        })
        .collect();
    let [app] = apps.as_slice() else {
        return Err(bad(format!(
            "the disk image holds {} apps, where a release holds one",
            apps.len()
        )));
    };
    if to.exists() {
        let _ = fs::remove_dir_all(to);
    }
    // ditto keeps what a bundle needs: its signature, links, attributes.
    run(Command::new("ditto").arg(app).arg(to)).map_err(|e| {
        bad(format!(
            "the app cannot be copied out of the disk image: {e}"
        ))
    })?;
    drop(detach);
    let _ = fs::remove_file(&file);
    let _ = fs::remove_dir(&mount);
    Ok(())
}

/// Whether the bundle at `new` is a whole Pace Remote: every program, the
/// right identifier, a signature that verifies.
#[cfg(target_os = "macos")]
fn whole(new: &Path) -> Result<(), InstallError> {
    use std::process::Command;
    let bad = |why: String| InstallError::BadArchive(why);
    for program in PROGRAMS {
        let file = new.join("Contents/MacOS").join(program_file(program));
        if !file.is_file() {
            return Err(InstallError::MissingProgram(program_file(program)));
        }
    }
    let plist = new.join("Contents/Info.plist");
    let identifier = run(Command::new("plutil")
        .args(["-extract", "CFBundleIdentifier", "raw", "-o", "-"])
        .arg(&plist))
    .map_err(|e| bad(format!("the app has no identifier: {e}")))?;
    if identifier.trim() != IDENTIFIER {
        return Err(bad(format!(
            "the app in the disk image is {}, not Pace Remote ({IDENTIFIER})",
            identifier.trim()
        )));
    }
    run(Command::new("codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(new))
    .map_err(|e| bad(format!("the new app's code signature does not verify: {e}")))?;
    Ok(())
}

/// When `running` is signed with a certificate, whether `new` is signed by
/// the same signer. An ad hoc signature names no signer to compare.
#[cfg(target_os = "macos")]
fn same_signer(running: &Path, new: &Path, deep: bool) -> Result<(), InstallError> {
    use std::process::Command;
    let Some(requirement) = designated(running).filter(|r| !r.starts_with("cdhash")) else {
        return Ok(());
    };
    let mut verify = Command::new("codesign");
    verify.args(["--verify", "--strict"]);
    if deep {
        verify.arg("--deep");
    }
    run(verify.arg(format!("-R={requirement}")).arg(new))
        .map(|_| ())
        .map_err(|e| {
            InstallError::BadArchive(format!(
                "the new app is not signed by whoever signed this one ({requirement}): {e}"
            ))
        })
}

/// The designated requirement of a signed bundle or program.
#[cfg(target_os = "macos")]
pub fn designated(path: &Path) -> Option<String> {
    let out = std::process::Command::new("codesign")
        .args(["-d", "-r-"])
        .arg(path)
        .output()
        .ok()?;
    // codesign prints it on standard error or output, by version.
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    text.lines().find_map(|l| {
        l.split_once("designated =>")
            .map(|(_, r)| r.trim().to_owned())
    })
}

/// Runs a system tool: its standard output, or what it said on failure.
#[cfg(target_os = "macos")]
fn run(command: &mut std::process::Command) -> Result<String, String> {
    let out = command
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{} ({})",
            String::from_utf8_lossy(&out.stderr).trim(),
            out.status
        ))
    }
}

/// Only a Mac's update is an app in a disk image: anywhere else this
/// refuses.
#[cfg(not(target_os = "macos"))]
pub fn stage(_image: &[u8], _running: &Path, _work: &Path, _to: &Path) -> Result<(), InstallError> {
    Err(InstallError::BadArchive(
        "it is a Mac disk image, which only a Mac takes".into(),
    ))
}

/// Only a Mac's update is an app in a disk image: anywhere else this
/// refuses.
#[cfg(not(target_os = "macos"))]
pub fn stage_programs(
    _image: &[u8],
    _running: &Path,
    _names: &[String],
    _work: &Path,
    _to: &Path,
) -> Result<(), InstallError> {
    Err(InstallError::BadArchive(
        "it is a Mac disk image, which only a Mac takes".into(),
    ))
}
