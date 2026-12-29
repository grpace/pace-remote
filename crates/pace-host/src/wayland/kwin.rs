//! KDE Plasma's direct route: KWin's own Wayland protocols,
//! `zkde_screencast_unstable_v1` for the picture and a screen made for the
//! session, `org_kde_kwin_fake_input` for the viewer's input. No dialog.
//!
//! KWin 6.8 and later give these two to any program outside a sandbox. An
//! older KWin gives them only to a program whose desktop entry lists them
//! under `X-KDE-Wayland-Interfaces`, which the packages install. Either way
//! they are private to KDE and may change without notice: a KWin that hides
//! them sends the host to the portal (`sharing`).

use super::{
    Failure,
    sharing::{Opened, Route, Started, Want},
};
use anyhow::{Context, anyhow, bail};
use std::{
    os::fd::AsRawFd,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};

#[allow(
    dead_code,
    non_camel_case_types,
    non_upper_case_globals,
    unused_imports
)]
#[allow(clippy::all)]
pub(super) mod protocol {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/kwin-private.xml");
    }
    use self::__interfaces::*;
    wayland_scanner::generate_client_code!("protocols/kwin-private.xml");
}

use protocol::{
    org_kde_kwin_fake_input::OrgKdeKwinFakeInput as FakeInput,
    zkde_screencast_stream_unstable_v1::{self as cast_stream, ZkdeScreencastStreamUnstableV1},
    zkde_screencast_unstable_v1::ZkdeScreencastUnstableV1 as Screencast,
};

/// The pointer's shape travels beside the picture.
const POINTER_METADATA: u32 = 4;
/// The name KWin is given for a screen made for a viewer. KWin remembers an
/// output's scale and place by name, so it stays the same.
pub const MADE_NAME: &str = "pace-remote";
const MADE_DESCRIPTION: &str = "Pace Remote";
/// How long KWin may take to name a stream's PipeWire node.
const NODE_WAIT: Duration = Duration::from_secs(5);

/// Whether this name is a screen a Pace Remote session made.
pub fn made_here(output: &str) -> bool {
    output.contains(MADE_NAME)
}

/// Whether KWin shows this program both protocols. Opens nothing.
pub fn offered() -> bool {
    super::globals().is_some_and(|g| {
        g.iter().any(|n| n == "zkde_screencast_unstable_v1")
            && g.iter().any(|n| n == "org_kde_kwin_fake_input")
    })
}

/// What a stream's events have said so far.
#[derive(Default)]
struct StreamNews {
    said: Mutex<Option<Result<u32, String>>>,
    came: Condvar,
}

impl StreamNews {
    fn tell(&self, news: Result<u32, String>) {
        let mut said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        said.get_or_insert(news);
        self.came.notify_all();
    }

    fn wait(&self) -> anyhow::Result<u32> {
        let said = self.said.lock().unwrap_or_else(|e| e.into_inner());
        let (said, _) = self
            .came
            .wait_timeout_while(said, NODE_WAIT, |s| s.is_none())
            .unwrap_or_else(|e| e.into_inner());
        match said.as_ref() {
            Some(Ok(node)) => Ok(*node),
            Some(Err(why)) => Err(anyhow!(Failure(format!("KWin refused the stream: {why}")))),
            None => Err(anyhow!(Failure(
                "KWin started no PipeWire stream".to_owned()
            ))),
        }
    }
}

/// One of KWin's outputs.
#[derive(Clone)]
struct KwinOutput {
    /// Its name in the registry, by which KWin says it has gone.
    global: u32,
    output: wl_output::WlOutput,
    name: Option<String>,
}

/// KWin's outputs now. One turned off and on again is a new global.
type Outputs = Arc<Mutex<Vec<KwinOutput>>>;

/// The state KWin's events land in, on the link's own thread.
#[derive(Default)]
struct Core {
    outputs: Outputs,
}

impl Core {
    fn add(
        &self,
        registry: &wl_registry::WlRegistry,
        global: u32,
        version: u32,
        qh: &QueueHandle<Self>,
    ) {
        let output = registry.bind(global, version.min(4), qh, global);
        self.outputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(KwinOutput {
                global,
                output,
                name: None,
            });
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Core {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => state.add(registry, name, version, qh),
            wl_registry::Event::GlobalRemove { name } => state
                .outputs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|o| o.global != name),
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Core {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event
            && let Some(output) = state
                .outputs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter_mut()
                .find(|o| o.global == global)
        {
            output.name = Some(name);
        }
    }
}

impl Dispatch<Screencast, ()> for Core {
    fn event(
        _: &mut Self,
        _: &Screencast,
        _: <Screencast as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<FakeInput, ()> for Core {
    fn event(
        _: &mut Self,
        _: &FakeInput,
        _: <FakeInput as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZkdeScreencastStreamUnstableV1, Arc<StreamNews>> for Core {
    fn event(
        _: &mut Self,
        _: &ZkdeScreencastStreamUnstableV1,
        event: cast_stream::Event,
        news: &Arc<StreamNews>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            cast_stream::Event::Created { node } => news.tell(Ok(node)),
            cast_stream::Event::Failed { error } => news.tell(Err(error)),
            // The PipeWire stream ends with it, which the capture sees.
            cast_stream::Event::Closed => news.tell(Err("the stream closed".to_owned())),
        }
    }
}

/// A running KWin session.
pub struct Link {
    conn: Connection,
    qh: QueueHandle<Core>,
    screencast: Screencast,
    fake: FakeInput,
    /// Every stream asked for, kept so they run until the session closes.
    streams: Mutex<Vec<ZkdeScreencastStreamUnstableV1>>,
    outputs: Outputs,
    stop: Arc<AtomicBool>,
    /// Said once: this KWin cannot type a character outside the layout.
    said_no_keysym: AtomicBool,
}

/// Runs KWin's events on their own thread until `stop` is set.
fn pump(mut queue: EventQueue<Core>, mut core: Core, stop: Arc<AtomicBool>) {
    let mut run = || -> anyhow::Result<()> {
        while !stop.load(Ordering::Relaxed) {
            queue.flush()?;
            let Some(guard) = queue.prepare_read() else {
                queue.dispatch_pending(&mut core)?;
                continue;
            };
            let mut fd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd for the live connection's descriptor.
            let ready = unsafe { libc::poll(&mut fd, 1, 100) };
            if ready > 0 {
                // Woken with nothing to read after all: not an end. A
                // link that stops reading has KWin drop it once its
                // events back up, and the made screen with it.
                match guard.read() {
                    Err(wayland_client::backend::WaylandError::Io(e))
                        if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    read => {
                        read?;
                    }
                }
            } else {
                drop(guard);
            }
            queue.dispatch_pending(&mut core)?;
        }
        Ok(())
    };
    if let Err(e) = run() {
        tracing::debug!("the connection to KWin ended: {e:#}");
    }
}

/// Creates and starts a session that shares `want`.
pub fn start(want: Want) -> anyhow::Result<Started> {
    let conn = Connection::connect_to_env().context("cannot reach KWin's Wayland socket")?;
    let (globals, mut queue) = registry_queue_init::<Core>(&conn)?;
    let qh = queue.handle();
    let screencast: Screencast = globals
        .bind(&qh, 1..=4, ())
        .map_err(|e| anyhow!(Failure(format!("KWin hides its screencast protocol: {e}"))))?;
    let fake: FakeInput = globals
        .bind(&qh, 4..=6, ())
        .map_err(|e| anyhow!(Failure(format!("KWin hides its input protocol: {e}"))))?;
    fake.authenticate(
        "Pace Remote".to_owned(),
        "Input from your own devices".to_owned(),
    );
    let mut core = Core::default();
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" {
            core.add(globals.registry(), global.name, global.version, &qh);
        }
    }
    queue.roundtrip(&mut core)?;
    let outputs = core.outputs.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    std::thread::Builder::new()
        .name("kwin".into())
        .spawn(move || pump(queue, core, stop2))
        .context("cannot start the thread that listens to KWin")?;
    let link = Link {
        conn: conn.clone(),
        qh,
        screencast,
        fake,
        streams: Mutex::new(Vec::new()),
        outputs,
        stop,
        said_no_keysym: AtomicBool::new(false),
    };
    let streams = match want {
        Want::Own => link.add_outputs(&[], None)?,
        Want::Made(width, height) => vec![link.make_screen(width, height)?],
        Want::Chosen(..) => bail!("a monitor chosen at the screen goes through the portal"),
    };
    if streams.is_empty() {
        bail!(Failure("KWin lists no output".to_owned()));
    }
    let bus = zbus::blocking::Connection::session()
        .context("cannot reach the desktop session's D-Bus")?;
    Ok(Started {
        route: Route::Kwin(link),
        conn: bus,
        streams,
        devices: 3,
        // KDE's clipboard goes through XWayland, as it does on the portal.
        clipboard: false,
        embedded_cursor: false,
    })
}

impl Link {
    fn stream(
        &self,
        ask: impl FnOnce(&Arc<StreamNews>) -> ZkdeScreencastStreamUnstableV1,
    ) -> anyhow::Result<u32> {
        let news = Arc::new(StreamNews::default());
        let stream = ask(&news);
        self.conn.flush().context("cannot talk to KWin")?;
        let node = news.wait();
        if node.is_err() {
            stream.close();
            let _ = self.conn.flush();
        } else {
            self.streams
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(stream);
        }
        node
    }

    /// A stream of each of KWin's outputs not in `open`, leaving out screens
    /// a session made.
    pub fn add_outputs(&self, open: &[String], made: Option<&str>) -> anyhow::Result<Vec<Opened>> {
        let now = self
            .outputs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut added = Vec::new();
        for o in &now {
            let Some(name) = &o.name else { continue };
            if open.contains(name) || made == Some(name.as_str()) || made_here(name) {
                continue;
            }
            let node = self.stream(|news| {
                self.screencast
                    .stream_output(&o.output, POINTER_METADATA, &self.qh, news.clone())
            })?;
            added.push(Opened {
                node,
                made: false,
                path: None,
                name: Some(name.clone()),
                position: None,
                size: None,
            });
        }
        Ok(added)
    }

    /// A new output of KWin's, `width` by `height`, for this session.
    fn make_screen(&self, width: u32, height: u32) -> anyhow::Result<Opened> {
        let version = self.screencast.version();
        if version < 2 {
            bail!(Failure("this KWin makes no screens of its own".to_owned()));
        }
        let node = self.stream(|news| {
            if version >= 4 {
                self.screencast.stream_virtual_output_with_description(
                    MADE_NAME.to_owned(),
                    MADE_DESCRIPTION.to_owned(),
                    width as i32,
                    height as i32,
                    1.0,
                    POINTER_METADATA,
                    &self.qh,
                    news.clone(),
                )
            } else {
                self.screencast.stream_virtual_output(
                    MADE_NAME.to_owned(),
                    width as i32,
                    height as i32,
                    1.0,
                    POINTER_METADATA,
                    &self.qh,
                    news.clone(),
                )
            }
        })?;
        let name = self.made_name();
        Ok(Opened {
            node,
            made: true,
            path: None,
            name,
            position: None,
            size: Some((width, height)),
        })
    }

    /// What KWin called the screen it just made, by asking it for its
    /// outputs on a connection of its own.
    fn made_name(&self) -> Option<String> {
        #[derive(Default)]
        struct Names(Vec<Option<String>>);
        impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Names {
            fn event(
                _: &mut Self,
                _: &wl_registry::WlRegistry,
                _: wl_registry::Event,
                _: &GlobalListContents,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
        impl Dispatch<wl_output::WlOutput, usize> for Names {
            fn event(
                state: &mut Self,
                _: &wl_output::WlOutput,
                event: wl_output::Event,
                &i: &usize,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let wl_output::Event::Name { name } = event {
                    state.0[i] = Some(name);
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let conn = Connection::connect_to_env().ok()?;
            let (globals, mut queue) = registry_queue_init::<Names>(&conn).ok()?;
            let qh = queue.handle();
            let mut names = Names::default();
            let mut kept = Vec::new();
            for global in globals.contents().clone_list() {
                if global.interface == "wl_output" && global.version >= 4 {
                    let i = names.0.len();
                    names.0.push(None);
                    kept.push(globals.registry().bind::<wl_output::WlOutput, _, _>(
                        global.name,
                        4,
                        &qh,
                        i,
                    ));
                }
            }
            queue.roundtrip(&mut names).ok()?;
            if let Some(name) = names.0.into_iter().flatten().find(|n| made_here(n)) {
                return Some(name);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }

    pub fn close(&self) {
        for stream in self
            .streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            stream.close();
        }
        if self.fake.version() >= 5 {
            self.fake.destroy();
        }
        let _ = self.conn.flush();
        self.stop.store(true, Ordering::Relaxed);
    }

    fn sent(&self) -> anyhow::Result<()> {
        self.conn
            .flush()
            .map_err(|e| anyhow!(Failure(format!("KWin refused input: {e}"))))
    }

    pub fn key(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.fake.keyboard_key(code as u32, down as u32);
        self.sent()
    }

    pub fn keysym(&self, keysym: u32, down: bool) -> anyhow::Result<()> {
        // Before version 6 KWin has no way to type a key by what it makes:
        // the character is left out, and the session goes on.
        if self.fake.version() < 6 {
            if !self.said_no_keysym.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    "this KWin types only what its keyboard layout has, so a character outside \
                     it is not typed: add a layout that has it in System Settings"
                );
            }
            return Ok(());
        }
        self.fake.keyboard_keysym(keysym, down as u32);
        self.sent()
    }

    pub fn button(&self, code: i32, down: bool) -> anyhow::Result<()> {
        self.fake.button(code as u32, down as u32);
        self.sent()
    }

    /// Scrolls `notches` on an axis. KWin passes the number on as a
    /// distance, with no word of notches, and programs count ten of it as
    /// one (Qt, GTK, Chromium).
    pub fn axis(&self, axis: u32, notches: f64) -> anyhow::Result<()> {
        const NOTCH: f64 = 10.0;
        self.fake.axis(axis, notches * NOTCH);
        self.sent()
    }

    pub fn motion(&self, dx: f64, dy: f64) -> anyhow::Result<()> {
        self.fake.pointer_motion(dx, dy);
        self.sent()
    }

    pub fn point(&self, x: f64, y: f64) -> anyhow::Result<()> {
        self.fake.pointer_motion_absolute(x, y);
        self.sent()
    }
}
