//! The host as a system service on Linux and macOS, so that a computer
//! nobody has signed in to, or that is locked, can be opened
//! (docs/architecture.md, "Linux and macOS: the System Service";
//! docs/security.md, "Linux and macOS: What Runs as Whom").
//!
//! Three kinds of process, each as little as its job needs:
//!
//! - **The service** (`pace-host run --system`), under an account of its
//!   own that owns nothing else. It holds the device key and the roster,
//!   listens, admits, and runs the session: transport and encoding. It can
//!   open no file of the owner's and starts no program for anyone.
//! - **The keeper** (`pace-host keeper`, Linux), the only part that is
//!   root. It has no network and reads nothing a caller wrote but a
//!   request's name: it hands the service the framebuffers the screen is
//!   showing, and keeps the keyboards, pointers and controllers the
//!   service makes (`/dev/uinput`, `/dev/uhid`), writing what the service
//!   types only while the screen is one it may type at. That is how the
//!   service sees and types at a login screen that belongs to no user
//!   (`keeper`, `relay`). On macOS that job is a launch agent in the login
//!   window's session.
//! - **The owner's helper** (`pace-host run`, as the account the service
//!   was installed for). Everything that is that person's: their shells
//!   and files, the clipboard and sound ([`helper`]).
//!
//! `policy` holds the decisions (what a viewer is shown, when the
//! clipboard is shared) as plain functions with one
//! table of tests, and `seat` reads what the computer's own screen is
//! showing from the login manager, which only root can change.

pub mod policy;

#[cfg(target_os = "linux")]
pub mod arrange;
#[cfg(target_os = "linux")]
pub mod console;
#[cfg(unix)]
pub mod desk;
#[cfg(target_os = "linux")]
pub mod drm;
#[cfg(unix)]
pub mod fdpass;
#[cfg(target_os = "linux")]
pub mod gpu;
#[cfg(target_os = "linux")]
pub mod guarded;
#[cfg(unix)]
pub mod helper;
#[cfg(target_os = "linux")]
mod hot_spot;
#[cfg(unix)]
pub mod install;
pub mod jobs;
#[cfg(target_os = "linux")]
pub mod keeper;
#[cfg(target_os = "linux")]
pub mod kms;
#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(target_os = "linux")]
pub mod relay;
#[cfg(unix)]
pub mod remote;
#[cfg(target_os = "linux")]
pub mod seat;
#[cfg(target_os = "linux")]
pub mod typing;

use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// The account the service runs as, made by the package.
pub const ACCOUNT: &str = "pace-remote";

/// What an install records, for every program on the computer to read and
/// only an administrator to write: whose computer this is.
pub use pace_network::machine::SystemService as Marker;

/// Where the system service keeps things. Every path is fixed, so that
/// nothing a less privileged account says can move one; a trial run names
/// another root (`--system-root`), which only whoever starts the process
/// can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    root: PathBuf,
}

impl Places {
    /// The real ones.
    pub fn system() -> Self {
        Self {
            root: PathBuf::from("/"),
        }
    }

    /// The same layout under `root`, for a trial run.
    pub fn under(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    /// Whether these are the real ones.
    pub fn real(&self) -> bool {
        self.root == Path::new("/")
    }

    /// The marker: only an administrator can write here.
    pub fn marker(&self) -> PathBuf {
        let real = pace_network::machine::system_service_marker();
        if self.real() {
            real
        } else {
            self.root.join(real.strip_prefix("/").unwrap_or(&real))
        }
    }

    /// The service's own data: its key, its settings as it last heard
    /// them, the roster it pinned. Readable by the service alone.
    pub fn state(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root
                .join("Library/Application Support/Pace Remote/service")
        } else {
            self.root.join("var/lib/pace-remote")
        }
    }

    /// What the service says about itself, for every account to read:
    /// nothing secret.
    pub fn status(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root.join("var/run/pace-remote/status.json")
        } else {
            self.root.join("run/pace-remote/status.json")
        }
    }

    /// The service's Tailscale node: its identity, for the service alone
    /// (`pace_network::node`).
    pub fn tailnet(&self) -> PathBuf {
        self.state().join(pace_network::machine::TAILNET)
    }

    /// Where that node answers the owner's programs. The folder is the
    /// service's own; the node asks the kernel who knocked.
    pub fn tailnet_door(&self) -> PathBuf {
        self.status().with_file_name("tailnet.sock")
    }

    /// Where a key the TPM sealed for the service is kept: root's, so the
    /// service's account cannot swap it. systemd opens it as it starts the
    /// service (`LoadCredentialEncrypted=`).
    #[cfg(target_os = "linux")]
    pub fn credential(&self, name: &str) -> PathBuf {
        self.marker().with_file_name(format!("{name}.cred"))
    }

    /// The keeper's socket (Linux): the service's account alone may
    /// connect.
    #[cfg(target_os = "linux")]
    pub fn keeper(&self) -> PathBuf {
        self.root.join("run/pace-remote-keeper.sock")
    }

    /// The folder the owner's helper listens in. It belongs to the owner,
    /// so no other account can listen there first; the service's account
    /// may enter it, and nobody else.
    pub fn owner_dir(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root.join("var/run/pace-remote-owner")
        } else {
            self.root.join("run/pace-remote-owner")
        }
    }

    /// The owner's helper's socket.
    pub fn helper(&self) -> PathBuf {
        self.owner_dir().join("helper.sock")
    }

    /// The marker, when an install made it: a plain file that belongs to
    /// root (or, for a trial root, to whoever runs this) and that nobody
    /// else may write. Anything else is not an install and reads as none.
    pub fn read_marker(&self) -> Option<Marker> {
        #[cfg(unix)]
        {
            let trusted_owner = if self.real() { 0 } else { my_uid() };
            pace_network::machine::read_system_service(&self.marker(), trusted_owner)
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// What the service says about itself, in a file every account may read
/// (`Places::status`): nothing secret, and what `service status`,
/// `doctor` and the app show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub version: String,
    pub pid: u32,
    /// When it started, in seconds since 1970.
    pub started: u64,
    /// What the computer's own screen is showing, in a few words.
    pub showing: String,
    /// How the screen is read, or why it cannot be.
    pub screen: Result<String, String>,
    /// Whether the owner's helper answers.
    pub helper: bool,
    /// The encoder the last session chose, and what it tried first and
    /// passed over: the service runs as an account of its own, so what a
    /// GPU's encoder does for it is not what it does for anyone else.
    /// `None` until a viewer has connected.
    #[serde(default)]
    pub encoder: Option<String>,
    /// The software encoder as the service finds it: which OpenH264 it
    /// may load, or why none.
    #[serde(default)]
    pub software: Option<Result<String, String>>,
    /// Each way the service listens now: its folder is its own, so this
    /// is how its owner's This Computer can say.
    #[serde(default)]
    pub reached: Vec<crate::reached::Reached>,
    /// The key it answers with: after `pace rekey` the new one, which the
    /// install's record does not know.
    #[serde(default)]
    pub host_key: Option<String>,
    /// The loopback-only QUIC address where local tools on this computer
    /// reach the service directly (Recent Activity, Invite a Guest).
    #[serde(default)]
    pub local_addr: Option<String>,
}

/// How a system service is reached, as it last said: for its owner's
/// programs, which cannot read its folder.
pub fn reached_by_service() -> Vec<crate::reached::Reached> {
    std::fs::read(Places::system().status())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Said>(&bytes).ok())
        .map(|said| said.reached)
        .unwrap_or_default()
}

/// What this process is, when the computer's host is a system service.
#[derive(Debug, Clone)]
pub struct Service {
    pub places: Places,
    pub marker: Marker,
}

static SERVICE: OnceLock<Service> = OnceLock::new();

/// Makes this process the service: from here its screen, input, clipboard
/// and sound, and everything a caller asks for as the owner, go to the
/// keeper and the owner's helper. Called once, before anything is served.
pub fn serve_as_service(places: Places) -> anyhow::Result<&'static Service> {
    let marker = places.read_marker().ok_or_else(|| {
        anyhow::anyhow!(
            "there is no system service installed here ({} is missing, or is not an \
             administrator's file). Install it with `pace share on --system`",
            places.marker().display()
        )
    })?;
    Ok(SERVICE.get_or_init(|| Service { places, marker }))
}

/// This process as the service, when it is.
pub fn service() -> Option<&'static Service> {
    SERVICE.get()
}

/// Whether this process is the service.
pub fn in_service() -> bool {
    SERVICE.get().is_some()
}

/// Whose computer this is, when its host is a system service: what the
/// owner's programs and everyone else's read to know it.
pub fn installed() -> Option<Marker> {
    Places::system().read_marker()
}

/// Trouble on this computer, not the connection's (the console cannot be
/// read, the screen is not the owner's to show): the viewer is told what
/// happened.
#[derive(Debug)]
pub struct Failure(pub String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

/// An error that is this computer's, in words for the viewer.
pub fn console_failure(text: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(Failure(text.into()))
}

/// What the computer's own screen is showing now, for the account the
/// service was installed for ([`policy::Console`]).
#[cfg(target_os = "linux")]
pub fn showing(owner: u32) -> policy::Console {
    seat::console(owner)
}

/// Keeps the service's word about itself current in the file every
/// account may read (`Places::status`), for as long as it runs.
#[cfg(unix)]
pub fn say_status(service: &'static Service, host_key: String) {
    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let _ = std::thread::Builder::new()
        .name("status".into())
        .spawn(move || {
            let path = service.places.status();
            let mut last = None;
            loop {
                let said = Said {
                    version: pace_update::VERSION.to_owned(),
                    pid: std::process::id(),
                    started,
                    showing: showing(service.marker.owner_uid).words().to_owned(),
                    screen: screen_status(),
                    helper: remote::helper_connected(),
                    encoder: ENCODER.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                    software: Some(software_status()),
                    reached: crate::reached::read(&service.places.state().join("host")),
                    host_key: Some(host_key.clone()),
                    local_addr: crate::reached::read_local(&service.places.state().join("host"))
                        .map(|a| a.to_string()),
                };
                if last.as_ref() != Some(&said)
                    && let Ok(text) = serde_json::to_vec_pretty(&said)
                {
                    let temp = path.with_extension("new");
                    use std::os::unix::fs::PermissionsExt;
                    if std::fs::write(&temp, text).is_ok() {
                        let _ =
                            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o644));
                        let _ = std::fs::rename(&temp, &path);
                    }
                    last = Some(said);
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
        });
}

/// How the last session read the screen, or why it could not: `Err`
/// before any session has tried.
#[cfg(unix)]
pub fn screen_status() -> Result<String, String> {
    SCREEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| {
            Err("no viewer has opened the screen since the service started".to_owned())
        })
}

/// Notes which encoder a session chose and what it passed over on the
/// way, for [`say_status`]. Only a system service keeps it.
#[cfg(unix)]
pub fn note_encoder(line: &str) {
    if in_service() {
        *ENCODER.lock().unwrap_or_else(|e| e.into_inner()) = Some(line.to_owned());
    }
}

#[cfg(unix)]
static ENCODER: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Which OpenH264 this process may load, or why none: asked again each
/// time, since a copy may arrive while the service runs.
#[cfg(unix)]
fn software_status() -> Result<String, String> {
    let found = crate::codec::find();
    match found.admitted.first() {
        Some(library) => Ok(library.describe()),
        None => Err(found.why_none(&[])),
    }
}

/// Notes how a session read the screen, for [`say_status`].
#[cfg(unix)]
pub fn note_screen(result: Result<String, String>) {
    *SCREEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
}

#[cfg(unix)]
static SCREEN: std::sync::Mutex<Option<Result<String, String>>> = std::sync::Mutex::new(None);

/// What the Mac's own screen is showing now ([`policy::Console`]).
#[cfg(target_os = "macos")]
pub fn showing(owner: u32) -> policy::Console {
    mac::showing(owner)
}

/// The user this process runs as.
#[cfg(unix)]
pub fn my_uid() -> u32 {
    // SAFETY: geteuid has no arguments and cannot fail.
    unsafe { libc::geteuid() }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// The marker says whose computer this is, and with it whose helper
    /// the service listens to: it is taken only from a plain file that
    /// nobody but its owner can write. (Under a trial root the owner is
    /// whoever runs the test; on a real system, root.)
    #[test]
    fn a_marker_others_could_write_is_not_an_install() {
        let root = std::env::temp_dir().join(format!("pace-marker-{}", std::process::id()));
        let places = Places::under(&root);
        let path = places.marker();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let marker = Marker {
            owner_uid: 1000,
            owner: "alex".into(),
            host_key: "sha256:00".into(),
            fleet: None,
            installed: 0,
            next_key: None,
        };
        let write = |mode: u32| {
            std::fs::write(&path, serde_json::to_vec(&marker).unwrap()).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        assert_eq!(places.read_marker(), None);
        write(0o644);
        assert_eq!(places.read_marker(), Some(marker.clone()));
        // Writable by its group, or by everyone.
        write(0o664);
        assert_eq!(places.read_marker(), None);
        write(0o646);
        assert_eq!(places.read_marker(), None);
        // A link to a file that would pass.
        write(0o644);
        let real = path.with_extension("real");
        std::fs::rename(&path, &real).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        assert_eq!(places.read_marker(), None);
        // The real system's marker must be root's: one that is this
        // user's is not an install there.
        assert!(Places::system().real());
        let _ = std::fs::remove_dir_all(&root);
    }
}
