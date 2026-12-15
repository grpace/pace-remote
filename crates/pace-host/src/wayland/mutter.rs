//! GNOME's direct route: Mutter's own `org.gnome.Mutter.ScreenCast` and
//! `org.gnome.Mutter.RemoteDesktop` on the session bus. One remote-desktop
//! session with a screen-cast session tied to it carries the picture, the
//! input and the clipboard, and shows no dialog.
//!
//! These interfaces are private to GNOME and promise no compatibility between
//! versions. Anything they refuse sends the host to the portal (`sharing`).
//! The calls here are written from the interfaces' published descriptions.

use super::{
    Failure,
    sharing::{Opened, Route, Started, Want},
};
use crate::display::desk;
use anyhow::{Context, anyhow, bail};
use std::{collections::HashMap, sync::mpsc, time::Duration};
use zbus::{
    blocking::{Connection, Proxy},
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const SCREEN_CAST: &str = "org.gnome.Mutter.ScreenCast";
const SCREEN_CAST_PATH: &str = "/org/gnome/Mutter/ScreenCast";
const SCREEN_CAST_SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const SCREEN_CAST_STREAM: &str = "org.gnome.Mutter.ScreenCast.Stream";
const REMOTE_DESKTOP: &str = "org.gnome.Mutter.RemoteDesktop";
const REMOTE_DESKTOP_PATH: &str = "/org/gnome/Mutter/RemoteDesktop";
pub const REMOTE_DESKTOP_SESSION: &str = "org.gnome.Mutter.RemoteDesktop.Session";

/// The pointer's shape travels beside the picture.
const CURSOR_METADATA: u32 = 2;
/// How long Mutter may take to name a stream's PipeWire node.
const NODE_WAIT: Duration = Duration::from_secs(5);

/// A proxy that reads nothing until asked, so a desktop without Mutter
/// costs no warning in the log.
fn plain(
    conn: &Connection,
    name: &'static str,
    path: &'static str,
) -> zbus::Result<Proxy<'static>> {
    zbus::blocking::proxy::Builder::new(conn)
        .destination(name)?
        .path(path)?
        .interface(name)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
}

/// Whether Mutter offers both interfaces on this session bus. Opens nothing.
pub fn offered() -> bool {
    let Ok(conn) = Connection::session() else {
        return false;
    };
    let version = |name: &'static str, path: &'static str| {
        plain(&conn, name, path).and_then(|p| p.get_property::<i32>("Version"))
    };
    version(SCREEN_CAST, SCREEN_CAST_PATH).is_ok()
        && version(REMOTE_DESKTOP, REMOTE_DESKTOP_PATH).is_ok()
}

/// A running Mutter session.
pub struct Link {
    remote: Proxy<'static>,
    cast: Proxy<'static>,
    /// The remote-desktop session's object, which also has the clipboard.
    path: OwnedObjectPath,
}

fn refused(what: &str, e: impl std::fmt::Display) -> anyhow::Error {
    anyhow!(Failure(format!("Mutter refused {what}: {e}")))
}

fn stream_options() -> HashMap<&'static str, Value<'static>> {
    let mut options = HashMap::new();
    options.insert("cursor-mode", Value::from(CURSOR_METADATA));
    options
}

/// The computer's own monitors: those on now that no session made.
fn own_connectors() -> anyhow::Result<Vec<String>> {
    Ok(desk::outputs_on(super::Desktop::Gnome)?
        .into_iter()
        .filter(|c| !desk::made_by_gnome(c))
        .collect())
}

/// A stream that exists and is waiting for Mutter to name its node.
struct Pending {
    path: OwnedObjectPath,
    proxy: Proxy<'static>,
    node: mpsc::Receiver<u32>,
    made: bool,
}

impl Pending {
    /// Subscribes before anything starts, so the node cannot slip past.
    fn new(conn: &Connection, path: OwnedObjectPath, made: bool) -> anyhow::Result<Self> {
        let proxy: Proxy<'static> = zbus::blocking::proxy::Builder::new(conn)
            .destination(SCREEN_CAST)?
            .path(path.clone())?
            .interface(SCREEN_CAST_STREAM)?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()?;
        let mut added = proxy.receive_signal("PipeWireStreamAdded")?;
        let (tx, node) = mpsc::channel();
        std::thread::Builder::new()
            .name("mutter-stream".into())
            .spawn(move || {
                if let Some(message) = added.next()
                    && let Ok(id) = message.body().deserialize::<u32>()
                {
                    let _ = tx.send(id);
                }
            })
            .context("cannot start a thread to wait for Mutter's stream")?;
        Ok(Self {
            path,
            proxy,
            node,
            made,
        })
    }

    fn opened(self, name: Option<String>) -> anyhow::Result<Opened> {
        let node = self
            .node
            .recv_timeout(NODE_WAIT)
            .map_err(|_| anyhow!(Failure("Mutter started no PipeWire stream".to_owned())))?;
        let parameters: HashMap<String, OwnedValue> =
            self.proxy.get_property("Parameters").unwrap_or_default();
        let pair = |key: &str| {
            parameters
                .get(key)
                .cloned()
                .and_then(|v| <(i32, i32)>::try_from(v).ok())
        };
        let name = name.or_else(|| {
            parameters
                .get("output-name")
                .and_then(|v| String::try_from(v.clone()).ok())
        });
        Ok(Opened {
            node,
            made: self.made,
            path: Some(self.path.as_str().to_owned()),
            name,
            position: pair("position"),
            size: pair("size")
                .filter(|&(w, h)| w > 0 && h > 0)
                .map(|(w, h)| (w as u32, h as u32)),
        })
    }
}

/// Creates and starts a session that shares `want`.
pub fn start(want: Want) -> anyhow::Result<Started> {
    let conn = Connection::session().context("cannot reach the desktop session's D-Bus")?;
    let remote_root = plain(&conn, REMOTE_DESKTOP, REMOTE_DESKTOP_PATH)?;
    let path: OwnedObjectPath = remote_root
        .call("CreateSession", &())
        .map_err(|e| refused("a remote-desktop session", e))?;
    let remote: Proxy<'static> = zbus::blocking::proxy::Builder::new(&conn)
        .destination(REMOTE_DESKTOP)?
        .path(path.clone())?
        .interface(REMOTE_DESKTOP_SESSION)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;
    // From here on a failure must not leave a session behind.
    let opened = open_on(&conn, &remote, path.clone(), want);
    if opened.is_err() {
        let _ = remote.call_noreply("Stop", &());
    }
    let (cast, streams, clipboard) = opened?;
    Ok(Started {
        route: Route::Mutter(Link { remote, cast, path }),
        conn,
        streams,
        devices: 3,
        clipboard,
        embedded_cursor: false,
    })
}

fn open_on(
    conn: &Connection,
    remote: &Proxy<'static>,
    _path: OwnedObjectPath,
    want: Want,
) -> anyhow::Result<(Proxy<'static>, Vec<Opened>, bool)> {
    let id: String = remote
        .get_property("SessionId")
        .map_err(|e| refused("its session's name", e))?;
    let cast_root = plain(conn, SCREEN_CAST, SCREEN_CAST_PATH)?;
    let mut properties: HashMap<&str, Value> = HashMap::new();
    properties.insert("remote-desktop-session-id", Value::from(id));
    let cast_path: OwnedObjectPath = cast_root
        .call("CreateSession", &(properties,))
        .map_err(|e| refused("a screen-cast session", e))?;
    let cast: Proxy<'static> = zbus::blocking::proxy::Builder::new(conn)
        .destination(SCREEN_CAST)?
        .path(cast_path)?
        .interface(SCREEN_CAST_SESSION)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()?;

    let mut pending: Vec<(Pending, Option<String>)> = Vec::new();
    match want {
        Want::Own => {
            let connectors = own_connectors()?;
            if connectors.is_empty() {
                bail!(Failure("GNOME lists no monitor that is on".to_owned()));
            }
            for connector in connectors {
                let stream: OwnedObjectPath = cast
                    .call("RecordMonitor", &(connector.as_str(), stream_options()))
                    .map_err(|e| refused("that monitor", e))?;
                pending.push((Pending::new(conn, stream, false)?, Some(connector)));
            }
        }
        Want::Made(..) => {
            let stream: OwnedObjectPath = cast
                .call("RecordVirtual", &(stream_options(),))
                .map_err(|e| refused("a screen of its own", e))?;
            pending.push((Pending::new(conn, stream, true)?, None));
        }
        Want::Chosen(..) => bail!("a monitor chosen at the screen goes through the portal"),
    }

    remote
        .call::<_, _, ()>("Start", &())
        .map_err(|e| refused("to start sharing", e))?;
    let mut streams = Vec::with_capacity(pending.len());
    for (stream, name) in pending {
        streams.push(stream.opened(name)?);
    }
    let options: HashMap<&str, Value> = HashMap::new();
    let clipboard = match remote.call::<_, _, ()>("EnableClipboard", &(options,)) {
        Ok(()) => true,
        Err(e) => {
            tracing::warn!("GNOME would not share its clipboard: {e}");
            false
        }
    };
    Ok((cast, streams, clipboard))
}

impl Link {
    /// The remote-desktop session's object, for the clipboard.
    pub fn path(&self) -> &OwnedObjectPath {
        &self.path
    }

    /// Opens a stream of each own monitor not in `open`, in the running
    /// session.
    pub fn add_monitors(
        &self,
        conn: &Connection,
        open: &[String],
        made: Option<&str>,
    ) -> anyhow::Result<Vec<Opened>> {
        let mut added = Vec::new();
        for connector in own_connectors()? {
            if open.contains(&connector) || made == Some(connector.as_str()) {
                continue;
            }
            let stream: OwnedObjectPath = self
                .cast
                .call("RecordMonitor", &(connector.as_str(), stream_options()))
                .map_err(|e| refused("that monitor", e))?;
            let pending = Pending::new(conn, stream, false)?;
            pending
                .proxy
                .call::<_, _, ()>("Start", &())
                .map_err(|e| refused("to start that monitor's stream", e))?;
            added.push(pending.opened(Some(connector))?);
        }
        Ok(added)
    }

    pub fn close(&self) {
        let _ = self.remote.call_noreply("Stop", &());
    }

    fn notify<B>(&self, method: &'static str, args: B) -> anyhow::Result<()>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.remote
            .call::<_, _, ()>(method, &args)
            .map_err(|e| anyhow!(Failure(format!("GNOME refused input: {e}"))))
    }

    pub fn key(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.notify("NotifyKeyboardKeycode", (code as u32, down))
    }

    pub fn keysym(&self, keysym: u32, down: bool) -> anyhow::Result<()> {
        self.notify("NotifyKeyboardKeysym", (keysym, down))
    }

    pub fn button(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.notify("NotifyPointerButton", (code, down))
    }

    pub fn axis(&self, axis: u32, steps: i32) -> anyhow::Result<()> {
        self.notify("NotifyPointerAxisDiscrete", (axis, steps))
    }

    pub fn motion(&self, dx: f64, dy: f64) -> anyhow::Result<()> {
        self.notify("NotifyPointerMotionRelative", (dx, dy))
    }

    pub fn point(&self, stream: &str, x: f64, y: f64) -> anyhow::Result<()> {
        self.notify("NotifyPointerMotionAbsolute", (stream, x, y))
    }
}
