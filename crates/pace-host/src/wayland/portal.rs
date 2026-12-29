//! The desktop portal's route to a sharing session (`sharing`): one
//! RemoteDesktop session with ScreenCast sources, spoken to over D-Bus with
//! `zbus`. KDE Plasma and GNOME use it when their direct route is not there
//! or refuses; other desktops have only this.
//!
//! Every monitor may be shared: the portal is asked for several sources
//! (`multiple`), and its dialog lets the owner pick one, several or (on
//! KDE) the whole workspace. Each source is a PipeWire stream with its
//! place and size on the desktop where the compositor says them; the
//! capture composes them into one picture and the input addresses each
//! by its stream.
//!
//! The owner's consent is asked once. The portal hands back a restore
//! token (persist mode 2: until the owner revokes it), which is kept in
//! the host's data directory, readable only by its owner, and offered the
//! next time, so a host started by the service at sign-in opens without a
//! dialog. Each `Start` returns a fresh token, which replaces the old one.
//!
//! A viewer that asks for a screen of its own size (`Want::Made`) gets a
//! session whose one source is a virtual output, which the desktop makes
//! for the session and takes away when it closes (KDE Plasma and GNOME do;
//! the portal's `AvailableSourceTypes` says so). The compositor sizes that
//! output by the stream it feeds, so the capture offers the viewer's size
//! there. Its consent is a token of its own.

use super::{
    Failure,
    sharing::{Opened, Route, Started, Want},
};
use anyhow::{Context, anyhow, bail};
use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
pub const SCREENCAST: &str = "org.freedesktop.portal.ScreenCast";
pub const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";

/// The file the restore token is kept in, in the host's data directory.
pub const TOKEN_FILE: &str = "wayland-portal-token";
/// And the token of a session whose source is a screen made for a viewer.
pub const MADE_TOKEN_FILE: &str = "wayland-portal-token-made";

// RemoteDesktop device types and ScreenCast source and cursor modes.
const DEVICE_KEYBOARD: u32 = 1;
const DEVICE_POINTER: u32 = 2;
const SOURCE_MONITOR: u32 = 1;
/// A virtual output made for the session.
pub const SOURCE_VIRTUAL: u32 = 4;
const CURSOR_EMBEDDED: u32 = 2;
const CURSOR_METADATA: u32 = 4;
/// Persist until the owner revokes it.
const PERSIST_UNTIL_REVOKED: u32 = 2;

/// A started portal session, which every input call names.
pub struct Link {
    /// The RemoteDesktop interface, for input.
    remote: Proxy<'static>,
    handle: OwnedObjectPath,
}

fn options() -> HashMap<&'static str, Value<'static>> {
    HashMap::new()
}

impl Link {
    /// A new connection to the PipeWire remote that carries the stream.
    pub fn open_pipewire_remote(&self, conn: &Connection) -> anyhow::Result<OwnedFd> {
        let fd: zbus::zvariant::OwnedFd = Proxy::new(conn, PORTAL, PORTAL_PATH, SCREENCAST)?
            .call("OpenPipeWireRemote", &(&self.handle, options()))
            .context("the portal would not open the screen's PipeWire stream")?;
        Ok(fd.into())
    }

    /// Sends one input notification and waits for the portal to take it.
    /// Sent without waiting, a burst (typed text) reached KWin out of
    /// order, a key's release ahead of its press, which left it repeating.
    fn notify<B>(&self, method: &'static str, args: B) -> anyhow::Result<()>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.remote
            .call::<_, _, ()>(method, &args)
            .map_err(|e| anyhow!(Failure(format!("the portal refused input: {e}"))))
    }

    pub fn key(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.notify(
            "NotifyKeyboardKeycode",
            (self.handle(), options(), code, down as u32),
        )
    }

    pub fn keysym(&self, keysym: u32, down: bool) -> anyhow::Result<()> {
        self.notify(
            "NotifyKeyboardKeysym",
            (self.handle(), options(), keysym as i32, down as u32),
        )
    }

    pub fn button(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.notify(
            "NotifyPointerButton",
            (self.handle(), options(), code, down as u32),
        )
    }

    pub fn axis(&self, axis: u32, steps: i32) -> anyhow::Result<()> {
        self.notify(
            "NotifyPointerAxisDiscrete",
            (self.handle(), options(), axis, steps),
        )
    }

    pub fn motion(&self, dx: f64, dy: f64) -> anyhow::Result<()> {
        self.notify("NotifyPointerMotion", (self.handle(), options(), dx, dy))
    }

    pub fn point(&self, node: u32, x: f64, y: f64) -> anyhow::Result<()> {
        self.notify(
            "NotifyPointerMotionAbsolute",
            (self.handle(), options(), node, x, y),
        )
    }

    pub fn handle(&self) -> ObjectPath<'_> {
        self.handle.as_ref()
    }

    pub fn close(&self, conn: &Connection) {
        if let Ok(session) = Proxy::new(
            conn,
            PORTAL,
            self.handle.as_ref(),
            "org.freedesktop.portal.Session",
        ) {
            let _ = session.call_noreply("Close", &());
        }
    }
}

/// Whether the desktop's screen is locked now, as its screen saver says:
/// GNOME's, then the freedesktop one that KDE answers. `false` when
/// neither answers. GNOME refuses to start screen sharing while the screen
/// is locked ("Session creation inhibited") and ends a running one,
/// pausing its stream; the portal itself gives no reason for either.
///
/// Neither is started for the asking: a computer with GNOME installed
/// beside KDE has GNOME's screen saver as a service that, started under
/// KDE, never answers, and the capture waited on it for good (seen when
/// One Screen turned a monitor off and its stream paused).
pub fn screen_locked(conn: &Connection) -> bool {
    [
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
        (
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
        ),
    ]
    .into_iter()
    .find_map(|(name, path)| {
        Proxy::new(conn, name, path, name)
            .ok()?
            .call_with_flags::<_, _, bool>(
                "GetActive",
                zbus::proxy::MethodFlags::NoAutoStart.into(),
                &(),
            )
            .ok()
            .flatten()
    })
    .unwrap_or(false)
}

/// Why a locked screen shows nothing, with `whose` ("desk's") in front:
/// no capital, no full stop. A GNOME that only blanked itself refuses the
/// same way, and is told apart by the login manager's word.
pub fn locked_words(whose: &str) -> String {
    if !pace_network::standin::only() && !crate::awake::session_locked() {
        return format!(
            "{whose} screen is blank, and its desktop shares no picture until someone moves the \
             mouse there. Turn its blanking off (GNOME: Settings, Power, Screen Blank, Never), or \
             share as the system service, which can wake it (`sudo pace share on --system`)"
        );
    }
    format!(
        "{whose} screen is locked, and its desktop shares no picture until someone unlocks it \
         there. To keep it open to your devices, turn off its automatic screen lock (GNOME: \
         Settings, Privacy & Security, Screen Lock)"
    )
}

/// The host's application ID, the name of its desktop entry
/// (`packaging/linux/com.paceremote.host.desktop`), which every Linux
/// package installs.
pub const APP_ID: &str = "com.paceremote.host";

/// Tells the portal which application this connection is, so its dialog
/// and the desktop's list of permissions name Pace Remote rather than "an
/// unidentifiable application": the portal finds the name and icon in the
/// desktop entry `APP_ID` names. Only an unsandboxed program can, once a
/// connection, and before any other call to the portal on it. A portal
/// older than 1.19 has no registry, and the dialog goes on without a name.
fn register(conn: &Connection) {
    let options: std::collections::HashMap<&str, zbus::zvariant::Value<'_>> =
        std::collections::HashMap::new();
    if let Err(e) = conn.call_method(
        Some(PORTAL),
        PORTAL_PATH,
        Some("org.freedesktop.host.portal.Registry"),
        "Register",
        &(APP_ID, options),
    ) {
        tracing::debug!("the portal was not told this is {APP_ID}: {e}");
    }
}

/// Creates, sets up and starts a RemoteDesktop session that shares `want`,
/// with the pointer sent as metadata.
pub fn start(token_path: Option<&Path>, want: Want) -> anyhow::Result<Started> {
    let conn = Connection::session().map_err(|e| {
        Failure(format!(
            "cannot reach the desktop session's D-Bus, where the screen-sharing portal \
             lives: {e}"
        ))
    })?;
    register(&conn);
    let remote = Proxy::new(&conn, PORTAL, PORTAL_PATH, REMOTE_DESKTOP)?;
    let screencast = Proxy::new(&conn, PORTAL, PORTAL_PATH, SCREENCAST)?;
    let sc_version: u32 = screencast.get_property("version").map_err(|e| {
        Failure(format!(
            "this desktop's portal has no screen sharing (ScreenCast: {e}). Run \
             `pace doctor` for what to install"
        ))
    })?;
    // Without RemoteDesktop (the wlroots portal), a ScreenCast session
    // alone: the screen is shared and the viewer's input is dropped.
    let rd_version: Option<u32> = remote.get_property("version").ok();
    if matches!(want, Want::Made(..)) {
        let types: u32 = screencast.get_property("AvailableSourceTypes").unwrap_or(0);
        if types & SOURCE_VIRTUAL == 0 {
            bail!(Failure(
                "this desktop's portal makes no screens of its own (it offers no virtual \
                 source)"
                    .to_owned()
            ));
        }
    }
    if rd_version.is_none() {
        tracing::warn!(
            "this desktop's portal has no remote control (RemoteDesktop): the screen is \
             shared view-only"
        );
    }
    let session_proxy = if rd_version.is_some() {
        &remote
    } else {
        &screencast
    };
    let mut requests = Requests::new(&conn)?;

    let mut options = HashMap::new();
    options.insert("session_handle_token", Value::from("paceremote"));
    let created = requests.call(session_proxy, "CreateSession", |opts| (opts,), options)?;
    let handle: String = created
        .get("session_handle")
        .cloned()
        .context("the portal created a session with no handle")?
        .try_into()
        .context("the portal's session handle is not a string")?;
    let handle = OwnedObjectPath::try_from(handle).context("the portal's session handle")?;
    let h = handle.clone();

    // Consent is remembered by RemoteDesktop 2 and later, or by ScreenCast
    // 4 and later in a session of its own.
    let token = token_path.and_then(read_token);
    let persist = |options: &mut HashMap<&'static str, Value<'_>>| {
        options.insert("persist_mode", Value::from(PERSIST_UNTIL_REVOKED));
        if let Some(token) = &token {
            options.insert("restore_token", Value::from(token.clone()));
        }
    };
    if let Some(version) = rd_version {
        let mut options = HashMap::new();
        options.insert("types", Value::from(DEVICE_KEYBOARD | DEVICE_POINTER));
        if version >= 2 {
            persist(&mut options);
        }
        requests.call(&remote, "SelectDevices", |opts| (&h, opts), options)?;
    }

    let mut options = HashMap::new();
    match want {
        Want::Own => {
            options.insert("types", Value::from(SOURCE_MONITOR));
            // Every monitor may be shared: the dialog lets the owner pick
            // several (or, on KDE, the whole workspace), and the viewer
            // then chooses among them.
            options.insert("multiple", Value::from(true));
        }
        // One screen, which the desktop makes for this session.
        Want::Made(..) => {
            options.insert("types", Value::from(SOURCE_VIRTUAL));
            options.insert("multiple", Value::from(false));
        }
        Want::Chosen(..) => {
            options.insert("types", Value::from(SOURCE_MONITOR));
            options.insert("multiple", Value::from(false));
        }
    }
    // The pointer's shape on its own where the portal hands it over; the
    // wlroots portals only draw it into the picture.
    let cursor_modes: u32 = screencast
        .get_property("AvailableCursorModes")
        .unwrap_or(CURSOR_METADATA);
    let cursor_mode = if cursor_modes & CURSOR_METADATA != 0 {
        CURSOR_METADATA
    } else {
        CURSOR_EMBEDDED
    };
    options.insert("cursor_mode", Value::from(cursor_mode));
    if rd_version.is_none() && sc_version >= 4 {
        persist(&mut options);
    }
    requests.call(&screencast, "SelectSources", |opts| (&h, opts), options)?;

    // Asked for before the session starts, or the portal will not give it.
    let asked_clipboard = rd_version.is_some()
        && super::portal_clipboard::offered(&conn)
        && super::portal_clipboard::request(&conn, &h);
    tracing::info!(
        "{}{}",
        if token.is_some() {
            "opening the screen-sharing session the owner allowed before"
        } else {
            "asking the owner to allow screen sharing: a dialog shows on this screen"
        },
        match want {
            Want::Own => String::new(),
            Want::Made(w, h) | Want::Chosen(w, h) => {
                format!(", for a {w}x{h} screen made for the viewer")
            }
        }
    );
    let started = requests.call(
        session_proxy,
        "Start",
        |opts| (&h, "", opts),
        HashMap::new(),
    )?;

    let clipboard = asked_clipboard
        && started
            .get("clipboard_enabled")
            .and_then(|v| bool::try_from(v).ok())
            .unwrap_or(false);
    let devices = started
        .get("devices")
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let streams: Vec<(u32, HashMap<String, OwnedValue>)> = started
        .get("streams")
        .cloned()
        .context("the portal shared no screen")?
        .try_into()
        .context("the portal's list of shared screens")?;
    if streams.is_empty() {
        bail!(Failure(
            "the portal shared no screen (none was chosen in its dialog)".to_owned()
        ));
    }
    let opened: Vec<Opened> = streams
        .into_iter()
        .map(|(node, props)| {
            tracing::debug!("the portal shares node {node}: {props:?}");
            let size = props
                .get("size")
                .cloned()
                .and_then(|v| <(i32, i32)>::try_from(v).ok())
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| (w as u32, h as u32));
            Opened {
                node,
                made: matches!(want, Want::Made(..)),
                path: None,
                name: props
                    .get("mapping_id")
                    .and_then(|v| String::try_from(v.clone()).ok()),
                position: props
                    .get("position")
                    .cloned()
                    .and_then(|v| <(i32, i32)>::try_from(v).ok()),
                size,
            }
        })
        .collect();
    if let (Some(path), Some(token)) = (
        token_path,
        started
            .get("restore_token")
            .and_then(|v| String::try_from(v.clone()).ok()),
    ) {
        match write_token(path, &token) {
            Ok(()) => tracing::info!(
                "the owner's consent is saved: the host will not ask again until it is revoked"
            ),
            Err(e) => tracing::warn!("cannot save the screen-sharing consent: {e:#}"),
        }
    }
    tracing::info!(
        "the desktop portal shares {}; the viewer may use {}",
        opened
            .iter()
            .map(|s| format!(
                "PipeWire node {} ({})",
                s.node,
                s.size.map_or("size not given".to_owned(), |(w, h)| format!(
                    "{w}x{h} at {},{} in desktop coordinates",
                    s.position.unwrap_or_default().0,
                    s.position.unwrap_or_default().1
                ))
            ))
            .collect::<Vec<_>>()
            .join(", "),
        match devices & (DEVICE_KEYBOARD | DEVICE_POINTER) {
            3 => "the keyboard and pointer",
            1 => "the keyboard only",
            2 => "the pointer only",
            _ => "neither keyboard nor pointer (view only)",
        }
    );
    let remote = zbus::blocking::proxy::Builder::new(&conn)
        .destination(PORTAL)?
        .path(PORTAL_PATH)?
        .interface(REMOTE_DESKTOP)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    Ok(Started {
        route: Route::Portal(Link { remote, handle }),
        conn,
        streams: opened,
        devices,
        clipboard,
        embedded_cursor: cursor_mode == CURSOR_EMBEDDED,
    })
}

/// Set as the host stops: no portal call is made from then on.
static STOPPING: AtomicBool = AtomicBool::new(false);
/// The portal calls waiting for their answer (a dialog on the desktop's
/// screen, as KDE's and GNOME's are), each by its number.
static WAITING: Mutex<Vec<(u32, mpsc::Sender<Answer>)>> = Mutex::new(Vec::new());

enum Answer {
    Came(Option<zbus::message::Message>),
    Stopping,
}

/// The host is stopping (Ctrl+C, or a service manager's stop): every
/// portal call waiting on a dialog nobody may answer withdraws it and
/// fails, so the stop is not held up by it.
pub fn stop_waiting() {
    STOPPING.store(true, Ordering::Relaxed);
    for (_, waiting) in WAITING.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
        let _ = waiting.send(Answer::Stopping);
    }
}

/// Portal calls that answer through a Request object's Response signal.
struct Requests<'c> {
    conn: &'c Connection,
    sender: String,
    count: u32,
}

impl<'c> Requests<'c> {
    fn new(conn: &'c Connection) -> anyhow::Result<Self> {
        let sender = conn
            .unique_name()
            .context("the D-Bus connection has no name")?
            .trim_start_matches(':')
            .replace('.', "_");
        Ok(Self {
            conn,
            sender,
            count: 0,
        })
    }

    /// Calls `method` with the arguments `args` builds around the options,
    /// and waits for its Response. Subscribes before calling, so the answer
    /// cannot slip past.
    fn call<'a, B>(
        &mut self,
        proxy: &Proxy<'_>,
        method: &'static str,
        args: impl FnOnce(HashMap<&'static str, Value<'a>>) -> B,
        mut options: HashMap<&'static str, Value<'a>>,
    ) -> anyhow::Result<HashMap<String, OwnedValue>>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.count += 1;
        let token = format!("paceremote{}_{}", std::process::id(), self.count);
        let path = format!("{PORTAL_PATH}/request/{}/{token}", self.sender);
        let request = Proxy::new(
            self.conn,
            PORTAL,
            path.clone(),
            "org.freedesktop.portal.Request",
        )?;
        let mut responses = request.receive_signal("Response")?;
        // The answer is waited for on a thread of its own, and a stop ends
        // the wait (a dialog can wait for good). Listed before the call, so
        // a stop meanwhile is not missed.
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        WAITING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((number, tx.clone()));
        let unlisted = || {
            WAITING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(n, _)| *n != number)
        };
        if STOPPING.load(Ordering::Relaxed) {
            unlisted();
            bail!(Failure("the host is stopping".to_owned()));
        }
        options.insert("handle_token", Value::from(token));
        let called: anyhow::Result<OwnedObjectPath> = proxy
            .call(method, &args(options))
            .with_context(|| format!("the desktop portal refused {method}"));
        if let Err(e) = called {
            unlisted();
            return Err(e);
        }
        // Left waiting when the host stops: it ends with the connection.
        let _ = std::thread::Builder::new()
            .name("portal answer".to_owned())
            .spawn(move || {
                let _ = tx.send(Answer::Came(responses.next()));
            });
        let answer = rx.recv();
        unlisted();
        let message = match answer {
            Ok(Answer::Came(Some(message))) => message,
            Ok(Answer::Came(None)) | Err(_) => {
                bail!("the desktop portal never answered {method}")
            }
            Ok(Answer::Stopping) => {
                // The dialog goes from the desktop's screen.
                let _ = request.call_noreply("Close", &());
                tracing::info!("the host is stopping: the desktop portal's dialog was withdrawn");
                bail!(Failure("the host is stopping".to_owned()));
            }
        };
        let (code, results): (u32, HashMap<String, OwnedValue>) = message
            .body()
            .deserialize()
            .with_context(|| format!("the desktop portal's answer to {method}"))?;
        match code {
            0 => Ok(results),
            1 => bail!(Failure(format!(
                "the owner of {} declined screen sharing in the dialog on its screen",
                crate::platform::hostname()
            ))),
            _ if screen_locked(self.conn) => bail!(Failure(locked_words(&format!(
                "{}'s",
                crate::platform::hostname()
            )))),
            _ => bail!(Failure(format!(
                "the desktop portal could not {}: it gave no reason (its log, \
                 `journalctl --user -u xdg-desktop-portal`, may say)",
                match method {
                    "Start" => "start screen sharing",
                    "SelectSources" => "choose a screen",
                    "SelectDevices" => "set up the keyboard and pointer",
                    _ => "create a screen-sharing session",
                }
            ))),
        }
    }
}

fn read_token(path: &Path) -> Option<String> {
    let token = std::fs::read_to_string(path).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

/// Saves the token readable and writable only by this user.
pub fn write_token(path: &Path, token: &str) -> anyhow::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt, os::unix::fs::PermissionsExt};
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("cannot write {}", path.display()))?;
    // An older file keeps its mode through `open`: narrow it too.
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(token.as_bytes())?;
    Ok(())
}

/// When the owner's consent was saved for a data directory, if it was.
pub fn token_saved(data_dir: &Path) -> Option<std::time::SystemTime> {
    let path: PathBuf = data_dir.join(TOKEN_FILE);
    read_token(&path)?;
    std::fs::metadata(&path).and_then(|m| m.modified()).ok()
}

/// Whether the desktop's consent for `want` is saved in a data directory.
pub fn consent_saved(data_dir: &Path, want: Want) -> bool {
    let file = match want {
        Want::Own => TOKEN_FILE,
        Want::Made(..) => MADE_TOKEN_FILE,
        Want::Chosen(..) => return false,
    };
    read_token(&data_dir.join(file)).is_some()
}

/// What the desktop's portal offers, read without starting a session (so
/// no dialog), for `doctor`.
pub struct Probe {
    /// ScreenCast's version and source types (monitor 1, window 2).
    pub screencast: Result<(u32, u32), String>,
    /// RemoteDesktop's version and device types (keyboard 1, pointer 2).
    pub remote: Result<(u32, u32), String>,
    /// The portal backends on the bus, running or startable, by the last
    /// part of their name (`kde`, `gnome`, `wlr`).
    pub backends: Vec<String>,
}

pub fn probe() -> Result<Probe, String> {
    let conn = Connection::session().map_err(|e| e.to_string())?;
    let get = |interface: &'static str, property: &'static str| -> Result<(u32, u32), String> {
        let proxy = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(&conn)
            .destination(PORTAL)
            .and_then(|b| b.path(PORTAL_PATH))
            .and_then(|b| b.interface(interface))
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
            .and_then(|b| b.build())
            .map_err(|e| e.to_string())?;
        let version: u32 = proxy.get_property("version").map_err(|e| e.to_string())?;
        let types: u32 = proxy.get_property(property).unwrap_or(0);
        Ok((version, types))
    };
    let screencast = get(SCREENCAST, "AvailableSourceTypes");
    let remote = get(REMOTE_DESKTOP, "AvailableDeviceTypes");
    let mut backends = Vec::new();
    if let Ok(bus) = zbus::blocking::fdo::DBusProxy::new(&conn) {
        let names = bus
            .list_names()
            .unwrap_or_default()
            .into_iter()
            .chain(bus.list_activatable_names().unwrap_or_default());
        for name in names {
            if let Some(backend) = name
                .as_str()
                .strip_prefix("org.freedesktop.impl.portal.desktop.")
                && !backends.iter().any(|b| b == backend)
            {
                backends.push(backend.to_owned());
            }
        }
    }
    backends.sort();
    Ok(Probe {
        screencast,
        remote,
        backends,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_consent_token_is_readable_only_by_its_owner() {
        let dir = std::env::temp_dir().join(format!("pace-token-{}", std::process::id()));
        let path = dir.join(TOKEN_FILE);
        std::fs::create_dir_all(&dir).unwrap();
        // A file left readable by others, as an older copy might be.
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_token(&path, "new-token").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(read_token(&path).as_deref(), Some("new-token"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
