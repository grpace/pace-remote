//! What the host learns from the compositor itself, as a plain Wayland
//! client, for the life of a sharing session (`sharing`):
//!
//! - The outputs (monitors) the compositor has: their names, and their
//!   places and sizes in its coordinates (logical pixels), which tell the
//!   capture where each shared monitor sits and whether one stream is the
//!   whole workspace.
//! - Each shared monitor's size and place in the compositor's coordinates,
//!   followed. Pointer positions go to the portal in those, while the
//!   picture comes in physical pixels. A route says them once, when the
//!   session starts, so a change of display scale or arrangement mid-session
//!   would leave clicks landing at the old scale; `xdg-output` keeps them
//!   current, including for an output that appears after the session began
//!   (a screen added for a viewer).
//! - The keyboard layout (the keymap every client is sent), which typed
//!   text is pressed by (`layout`).

use super::layout::{self, Stroke};
use std::{
    collections::HashMap,
    os::fd::{AsRawFd, OwnedFd},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_keyboard, wl_output, wl_registry, wl_seat},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

/// A size packed into one word, so readers on the input path take no lock.
pub fn pack(w: u32, h: u32) -> u64 {
    (w as u64) << 32 | h as u64
}

pub fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

/// One of the compositor's outputs (monitors), as `wl_output` and
/// `xdg-output` describe it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Output {
    /// Its connector's name (`DP-1`), stable while it is plugged in.
    pub name: Option<String>,
    /// What it is, for a person ("Dell Inc. DELL U2720Q").
    pub description: Option<String>,
    /// Its place and size in the compositor's coordinates.
    pub position: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
}

/// A shared monitor's size and place in the compositor's coordinates,
/// followed, each packed into one word so the input path takes no lock
/// (0 when unknown).
#[derive(Debug, Default)]
pub struct Geometry {
    pub size: AtomicU64,
    pub position: AtomicU64,
}

impl Geometry {
    pub fn new(position: Option<(i32, i32)>, size: Option<(u32, u32)>) -> Self {
        Geometry {
            size: AtomicU64::new(size.map_or(0, |(w, h)| pack(w, h))),
            position: AtomicU64::new(position.map_or(0, |(x, y)| pack(x as u32, y as u32))),
        }
    }

    pub fn size(&self) -> Option<(u32, u32)> {
        match self.size.load(Ordering::Relaxed) {
            0 => None,
            v => Some(unpack(v)),
        }
    }

    pub fn position(&self) -> (i32, i32) {
        let (x, y) = unpack(self.position.load(Ordering::Relaxed));
        (x as i32, y as i32)
    }
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    /// Each output's name in the registry, and whether it is still there.
    globals: Vec<(u32, bool)>,
    /// What the outputs are bound with, to take in one that appears later.
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    objects: Vec<(wl_output::WlOutput, zxdg_output_v1::ZxdgOutputV1)>,
    /// A keymap the compositor sent and that is not yet read.
    keymap: Option<(OwnedFd, u32)>,
    /// Each output's current mode in pixels, and whether it is turned a
    /// quarter, by the same index as `outputs`.
    modes: Vec<(Option<(i32, i32)>, bool)>,
}

impl State {
    fn add_output(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        version: u32,
        qh: &QueueHandle<Self>,
    ) {
        let Some(manager) = self.manager.clone() else {
            return;
        };
        let i = self.outputs.len();
        self.outputs.push(Output::default());
        self.modes.push((None, false));
        self.globals.push((name, true));
        let output: wl_output::WlOutput = registry.bind(name, version.min(4), qh, i);
        let xdg = manager.get_xdg_output(&output, qh, i);
        self.objects.push((output, xdg));
    }

    /// The outputs that are still there.
    fn present(&self) -> Vec<Output> {
        self.outputs
            .iter()
            .zip(&self.globals)
            .filter(|(_, (_, here))| *here)
            .map(|(o, _)| o.clone())
            .collect()
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            state.keymap = Some((fd, size));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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
            } if interface == "wl_output" => state.add_output(registry, name, version, qh),
            wl_registry::Event::GlobalRemove { name } => {
                for global in &mut state.globals {
                    if global.0 == name {
                        global.1 = false;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Name { name } => state.outputs[i].name = Some(name),
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                width,
                height,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                state.modes[i].0 = Some((width, height));
            }
            wl_output::Event::Geometry {
                transform: WEnum::Value(transform),
                ..
            } => {
                use wl_output::Transform as T;
                state.modes[i].1 =
                    matches!(transform, T::_90 | T::_270 | T::Flipped90 | T::Flipped270);
            }
            wl_output::Event::Description { description } => {
                state.outputs[i].description = Some(description);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_manager_v1::ZxdgOutputManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zxdg_output_manager_v1::ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        &i: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                state.outputs[i].position = Some((x, y));
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                state.outputs[i].size = Some((width, height));
            }
            zxdg_output_v1::Event::Name { name } => {
                state.outputs[i].name.get_or_insert(name);
            }
            zxdg_output_v1::Event::Description { description } => {
                state.outputs[i].description.get_or_insert(description);
            }
            _ => {}
        }
    }
}

/// A shared monitor, as its route described it, and what the compositor
/// says of it since.
#[derive(Debug, Default)]
pub struct Tracked {
    /// The output's name, once known: a screen made for the session gets
    /// one only after the compositor has made it.
    name: Mutex<Option<String>>,
    /// Which of the compositor's outputs it was matched to.
    matched: Mutex<Option<usize>>,
    /// Where the route said it is, in the compositor's coordinates.
    pub position: Option<(i32, i32)>,
    pub size: Option<(u32, u32)>,
    pub geometry: Geometry,
}

impl Tracked {
    pub fn new(
        name: Option<String>,
        position: Option<(i32, i32)>,
        size: Option<(u32, u32)>,
    ) -> Self {
        Self {
            name: Mutex::new(name),
            matched: Mutex::new(None),
            position,
            size,
            geometry: Geometry::new(position, size),
        }
    }

    pub fn name(&self) -> Option<String> {
        self.name.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Names the output once the compositor has made it, so it is followed.
    pub fn set_name(&self, name: String) {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = Some(name);
        *self.matched.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// The monitors a session shares, which a session can add to.
pub type TrackedList = Arc<Mutex<Vec<Arc<Tracked>>>>;
/// The compositor's outputs as they are now.
pub type OutputList = Arc<Mutex<Vec<Output>>>;

/// The keyboard layout, as the strokes that type each keysym.
pub type Strokes = Arc<Mutex<Option<Arc<HashMap<u32, Stroke>>>>>;

/// Starts following the compositor's outputs into `outputs` and each shared
/// monitor's geometry (counting changes in `changes`) and the keyboard
/// layout into `strokes`, until `stop` is set. Returns once the outputs are
/// read (they stay empty when the compositor cannot be reached or has no
/// `xdg-output`; the route's sizes and places then stay, and text goes by
/// keysym).
pub fn follow(
    tracked: TrackedList,
    outputs: OutputList,
    changes: Arc<AtomicU32>,
    strokes: Strokes,
    stop: Arc<AtomicBool>,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("compositor".into())
        .spawn(move || {
            if let Err(e) = run(&tracked, &outputs, &changes, &strokes, &stop, tx) {
                tracing::warn!(
                    "cannot follow the shared monitors' scale ({e:#}); pointer positions \
                     keep the scale given at the start"
                );
            }
        });
    if let Err(e) = spawned {
        tracing::debug!("cannot start the compositor watcher: {e}");
        return;
    }
    let _ = rx.recv_timeout(Duration::from_secs(2));
}

/// The compositor's outputs as it lists them now, on a connection of
/// their own that shares nothing: for choosing a guest's screen while no
/// picture is open (`crate::display::list_monitors`). Named and placed as
/// the capture names them (the connector's name as the id, the
/// description as the name), each the size of its current mode in pixels.
pub fn monitors_now() -> anyhow::Result<Vec<pace_protocol::monitor::Monitor>> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State {
        manager: Some(globals.bind(&qh, 1..=3, ())?),
        ..State::default()
    };
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" {
            state.add_output(globals.registry(), global.name, global.version, &qh);
        }
    }
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    let primary = crate::display::desk::primary_output(super::desktop());
    let mut logical = Vec::new();
    let mut monitors: Vec<pace_protocol::monitor::Monitor> = state
        .outputs
        .iter()
        .zip(&state.modes)
        .enumerate()
        .filter_map(|(i, (o, &(mode, turned)))| {
            let (x, y) = o.position?;
            let (w, h) = match mode {
                Some((w, h)) if turned => (h, w),
                Some(size) => size,
                None => o.size?,
            };
            let (lw, lh) = o.size.unwrap_or((w, h));
            logical.push(pace_protocol::monitor::Area {
                x,
                y,
                width: lw.max(0) as u32,
                height: lh.max(0) as u32,
            });
            let id = o
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{}", i + 1));
            let name = o
                .description
                .clone()
                .filter(|d| !d.trim().is_empty())
                .unwrap_or_else(|| id.clone());
            Some(pace_protocol::monitor::Monitor {
                primary: primary.as_deref() == Some(id.as_str()),
                id,
                name,
                x,
                y,
                width: w.max(0) as u32,
                height: h.max(0) as u32,
                arranged: None,
            })
        })
        .collect();
    // On one grid of pixels, each at its own, as a capture lists them.
    let pixels: Vec<(u32, u32)> = monitors.iter().map(|m| (m.width, m.height)).collect();
    let placed = crate::composite::place(&logical, &pixels);
    let arranged = crate::composite::arranged(&logical, &pixels);
    for ((m, a), arranged) in monitors.iter_mut().zip(placed).zip(arranged) {
        (m.x, m.y, m.arranged) = (a.x, a.y, arranged);
    }
    Ok(monitors)
}

/// Reads a keymap the compositor sent into `strokes`.
fn read_keymap(fd: OwnedFd, size: u32, strokes: &Strokes) {
    let mut text = vec![0u8; size as usize];
    // SAFETY: reads into a buffer of `size` bytes from a descriptor this
    // owns; the keymap fd may be read-only and shared, so it is not mapped
    // writable.
    let read = unsafe { libc::pread(fd.as_raw_fd(), text.as_mut_ptr().cast(), text.len(), 0) };
    if read <= 0 {
        tracing::debug!("cannot read the compositor's keymap");
        return;
    }
    text.truncate(read as usize);
    match layout::strokes(&String::from_utf8_lossy(&text)) {
        Ok(found) => {
            tracing::debug!("the keyboard layout types {} keysyms", found.len());
            *strokes.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(found));
        }
        Err(e) => tracing::warn!("typed text goes by keysym only: {e}"),
    }
}

fn run(
    tracked: &TrackedList,
    outputs: &OutputList,
    changes: &AtomicU32,
    strokes: &Strokes,
    stop: &AtomicBool,
    ready: std::sync::mpsc::Sender<()>,
) -> anyhow::Result<()> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let qh = queue.handle();
    let mut state = State::default();
    // The keyboard first: the layout matters even without xdg-output.
    let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=5, ()).ok();
    let keyboard = seat.as_ref().map(|s| s.get_keyboard(&qh, ()));
    state.manager = Some(globals.bind(&qh, 1..=3, ())?);
    for global in globals.contents().clone_list() {
        if global.interface == "wl_output" {
            state.add_output(globals.registry(), global.name, global.version, &qh);
        }
    }
    queue.roundtrip(&mut state)?;
    queue.roundtrip(&mut state)?;
    if let Some((fd, len)) = state.keymap.take() {
        read_keymap(fd, len, strokes);
    }

    // Each shared monitor's output: by name, else by place and size, else
    // the only one. A stream of the whole workspace matches none.
    let matching = |state: &State, t: &Tracked, count: usize| -> Option<usize> {
        let name = t.name();
        let here = |i: &usize| state.globals[*i].1;
        let all = || (0..state.outputs.len()).filter(here);
        all()
            .find(|&i| name.is_some() && state.outputs[i].name == name)
            .or_else(|| {
                all().find(|&i| {
                    let o = &state.outputs[i];
                    t.position.is_some()
                        && o.position == t.position
                        && o.size.map(|(w, h)| (w as u32, h as u32)) == t.size
                })
            })
            .or_else(|| {
                let mut only = all();
                match (only.next(), only.next(), count) {
                    (Some(i), None, 1) => Some(i),
                    _ => None,
                }
            })
    };
    let publish = |state: &State| {
        *outputs.lock().unwrap_or_else(|e| e.into_inner()) = state.present();
        let list = tracked.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let count = list.len();
        for t in &list {
            let index = {
                let mut matched = t.matched.lock().unwrap_or_else(|e| e.into_inner());
                if matched.is_none_or(|i| !state.globals[i].1) {
                    *matched = matching(state, t, count);
                }
                *matched
            };
            let Some(o) = index.map(|i| &state.outputs[i]) else {
                continue;
            };
            let g = &t.geometry;
            let mut moved = false;
            if let Some((w, h)) = o.size
                && w > 0
                && h > 0
            {
                let new = pack(w as u32, h as u32);
                if g.size.swap(new, Ordering::Relaxed) != new {
                    tracing::info!("a shared monitor is {w}x{h} in desktop coordinates");
                    moved = true;
                }
            }
            if let Some((x, y)) = o.position {
                let new = pack(x as u32, y as u32);
                moved |= g.position.swap(new, Ordering::Relaxed) != new;
            }
            if moved {
                changes.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
    publish(&state);
    let _ = ready.send(());

    while !stop.load(Ordering::Relaxed) {
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            queue.dispatch_pending(&mut state)?;
            continue;
        };
        let mut fd = libc::pollfd {
            fd: guard.connection_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd for the live connection's descriptor.
        let ready =
            unsafe { libc::poll(&mut fd, 1, Duration::from_millis(250).as_millis() as i32) };
        if ready > 0 {
            guard.read()?;
        } else {
            drop(guard);
        }
        queue.dispatch_pending(&mut state)?;
        publish(&state);
        // A new layout (the owner switched it, or changed keyboards).
        if let Some((fd, len)) = state.keymap.take() {
            read_keymap(fd, len, strokes);
        }
    }
    drop((keyboard, seat));
    Ok(())
}
