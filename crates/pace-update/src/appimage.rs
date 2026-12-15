//! Running from an AppImage: one file that holds the four programs and
//! mounts itself somewhere new at every run.
//!
//! Inside one, a program's own path (`/tmp/.mount_…/usr/bin/pace-host`)
//! is gone when the run ends. Whatever has to start the program again
//! later (the service, the launcher entry, an ssh_config's proxy command,
//! an agent program's MCP entry, the updater) must name the AppImage file
//! and the program inside it instead: [`Lasting`] is that command, and
//! every place that writes a program's path down asks for it.
//!
//! The AppImage's `AppRun` says where the file and its mount are, in
//! [`FILE_VARIABLE`] and [`DIR_VARIABLE`]. They are believed only when
//! the running program really is inside that mount: a shell started by
//! an AppImage (a terminal, a remote session of a host that runs from
//! one) hands its environment to every program run in it, and one of
//! those may be another copy of Pace Remote.

use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

/// Set by `AppRun`: the AppImage file.
pub const FILE_VARIABLE: &str = "PACE_APPIMAGE";
/// Set by `AppRun`: where the AppImage is mounted for this run.
pub const DIR_VARIABLE: &str = "PACE_APPDIR";
/// The AppImage runtime's own switch: unpack to a temporary folder and
/// run from there, for a system without FUSE.
const UNPACK_VARIABLE: &str = "APPIMAGE_EXTRACT_AND_RUN";

/// The AppImage a program runs from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppImage {
    /// The file itself: the one path that outlives this run.
    pub file: PathBuf,
    /// Where it is mounted, or was unpacked, for this run.
    pub dir: PathBuf,
    /// Whether it is mounted. `false` when the runtime unpacked it for
    /// this run because the system has no FUSE (or was told to).
    pub mounted: bool,
}

/// The AppImage this program runs from, if it does.
pub fn running() -> Option<&'static AppImage> {
    static RUNNING: std::sync::OnceLock<Option<AppImage>> = std::sync::OnceLock::new();
    RUNNING
        .get_or_init(|| {
            if !cfg!(target_os = "linux") {
                return None;
            }
            let exe = std::env::current_exe().ok()?;
            let mut found = decide(
                std::env::var_os(FILE_VARIABLE),
                std::env::var_os(DIR_VARIABLE),
                &exe.canonicalize().unwrap_or(exe),
            )?;
            found.mounted = is_mount(&found.dir);
            Some(found)
        })
        .as_ref()
}

/// Whether the two variables describe the AppImage `exe` (canonical) runs
/// from: only when the program is inside the folder they name and the
/// file they name is there.
fn decide(file: Option<OsString>, dir: Option<OsString>, exe: &Path) -> Option<AppImage> {
    let (file, dir) = (PathBuf::from(file?), PathBuf::from(dir?));
    if !file.is_absolute() || !file.is_file() {
        return None;
    }
    let dir = dir.canonicalize().ok()?;
    exe.starts_with(&dir).then_some(AppImage {
        file,
        dir,
        mounted: true,
    })
}

/// Whether `dir` is where a file system is mounted: it is on another
/// device than the folder that holds it.
#[cfg(unix)]
fn is_mount(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let device = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    match (device(dir), dir.parent().and_then(device)) {
        (Some(own), Some(parent)) => own != parent,
        _ => true,
    }
}

#[cfg(not(unix))]
fn is_mount(_dir: &Path) -> bool {
    true
}

/// A command that starts one of this copy's programs and still works
/// after this run has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lasting {
    /// The program to run: the AppImage itself when this copy is one.
    pub program: PathBuf,
    /// What goes before the program's own arguments. Empty unless the
    /// copy is an AppImage, which is told which of its programs to run.
    pub args: Vec<OsString>,
    /// The file that has to stay where it is for the command to work:
    /// the AppImage, or the program itself.
    pub file: PathBuf,
}

impl Lasting {
    /// The command for the running program, whose name (`pace-host`,
    /// `pace`) is `name`.
    pub fn of_this_program(name: &str) -> io::Result<Self> {
        if let Some(app) = running() {
            return Ok(Self::in_appimage(app, name));
        }
        let exe = std::env::current_exe()?;
        let exe = exe.canonicalize().unwrap_or(exe);
        // Windows' canonical form starts with \\?\, which some tools refuse.
        #[cfg(windows)]
        let exe = PathBuf::from(
            exe.to_string_lossy()
                .strip_prefix(r"\\?\")
                .map_or_else(|| exe.to_string_lossy().into_owned(), str::to_owned),
        );
        Ok(Self {
            program: exe.clone(),
            args: vec![],
            file: exe,
        })
    }

    /// The command for another of this copy's programs, `name`: in the
    /// same AppImage, or beside the running program.
    pub fn of(name: &str) -> io::Result<Self> {
        if let Some(app) = running() {
            return Ok(Self::in_appimage(app, name));
        }
        let own = Self::of_this_program(name)?;
        let program = own
            .program
            .with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if !program.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not there", program.display()),
            ));
        }
        Ok(Self {
            program: program.clone(),
            args: vec![],
            file: program,
        })
    }

    fn in_appimage(app: &AppImage, name: &str) -> Self {
        if app.mounted {
            return Self {
                program: app.file.clone(),
                args: vec![name.into()],
                file: app.file.clone(),
            };
        }
        // No FUSE here: the file can only run unpacked, so what starts it
        // again has to ask for that too. Slower at every start (it unpacks
        // each time), which docs/linux.md says, with the better way.
        Self {
            program: "/usr/bin/env".into(),
            args: vec![
                format!("{UNPACK_VARIABLE}=1").into(),
                app.file.clone().into(),
                name.into(),
            ],
            file: app.file.clone(),
        }
    }

    /// Every word of it, the program first.
    pub fn words(&self) -> Vec<OsString> {
        let mut words = vec![self.program.clone().into_os_string()];
        words.extend(self.args.iter().cloned());
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An AppImage is believed only by a program inside its mount: the
    /// variables reach every program started from a shell an AppImage
    /// opened, and a service or launcher entry written from a stale one
    /// would start somebody else's file.
    #[test]
    fn only_a_program_inside_the_mount_runs_from_the_appimage() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("pace-remote.AppImage");
        std::fs::write(&file, b"x").unwrap();
        let mount = tmp.path().join("mount");
        std::fs::create_dir_all(mount.join("usr/bin")).unwrap();
        let mount = mount.canonicalize().unwrap();
        let inside = mount.join("usr/bin/pace-host");
        let var = |p: &Path| Some(p.as_os_str().to_owned());

        let found = decide(var(&file), var(&mount), &inside).unwrap();
        assert_eq!(found.file, file);
        // Installed some other way, run from a shell an AppImage started.
        assert_eq!(
            decide(var(&file), var(&mount), Path::new("/usr/bin/pace-host")),
            None
        );
        // A folder that only starts with the mount's name is not inside it.
        let beside = tmp.path().join("mount-2/usr/bin/pace-host");
        assert_eq!(decide(var(&file), var(&mount), &beside), None);
        // The file is gone, or only one of the two is set.
        assert_eq!(
            decide(var(&tmp.path().join("gone")), var(&mount), &inside),
            None
        );
        assert_eq!(decide(None, var(&mount), &inside), None);
        assert_eq!(decide(var(&file), None, &inside), None);
    }
}
