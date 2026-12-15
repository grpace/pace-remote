//! The agent's mark on a Wayland desktop: each piece a layer-shell
//! surface in the overlay layer of its monitor (KDE Plasma, wlroots
//! desktops: Sway, Hyprland and others). Only the chip takes clicks; every
//! other piece has an empty input region. GNOME offers no layer shell, so
//! there the mark is drawn through X11 (Xwayland) where it runs.
//!
//! On KDE Plasma the pieces are left out of every screencast with KWin's
//! own Exclude From Capture, which a small KWin script sets on this
//! process's windows. Other compositors have no such thing.

use super::{Backend, Heard, Kind, Located, Rect, Slot};
use anyhow::{Context, bail};
use pace_protocol::monitor::Monitor;
use std::{
    collections::HashMap,
    os::fd::{AsFd, FromRawFd, OwnedFd},
};
use tiny_skia::Pixmap;
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_output, wl_pointer, wl_region, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

/// One of the desktop's outputs, as it said.
#[derive(Default)]
struct Output {
    output: Option<wl_output::WlOutput>,
    name: Option<String>,
    scale: i32,
    /// Its place and size in the desktop's logical pixels.
    logical: Option<(i32, i32, i32, i32)>,
    mode: (i32, i32),
}

struct Surface {
    surface: wl_surface::WlSurface,
    layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    buffer: Option<wl_buffer::WlBuffer>,
    configured: bool,
    output: u32,
}

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
    surfaces: HashMap<Slot, Surface>,
    heard: Vec<Heard>,
    /// The chip the pointer is over, and where.
    over: Option<(Slot, f64, f64)>,
    down: bool,
}

/// The mark's surfaces on this Wayland desktop.
pub struct Marks {
    queue: EventQueue<State>,
    qh: QueueHandle<State>,
    state: State,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    layers: zwlr_layer_shell_v1::ZwlrLayerShellV1,
    _seat: Option<wl_seat::WlSeat>,
    /// KWin's script that leaves the mark out of screencasts, by name.
    script: Option<String>,
}

impl Marks {
    pub fn open() -> anyhow::Result<Self> {
        let conn = Connection::connect_to_env().context("cannot reach the Wayland display")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let compositor: wl_compositor::WlCompositor = globals
            .bind(&qh, 4..=6, ())
            .context("the compositor has no wl_compositor")?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).context("no wl_shm")?;
        let layers: zwlr_layer_shell_v1::ZwlrLayerShellV1 = globals
            .bind(&qh, 1..=4, ())
            .context("this compositor has no layer shell (GNOME has none)")?;
        let xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1> =
            globals.bind(&qh, 2..=3, ()).ok();
        let seat: Option<wl_seat::WlSeat> = globals.bind(&qh, 1..=7, ()).ok();
        let mut state = State::default();
        for global in globals.contents().clone_list() {
            if global.interface == "wl_output" {
                let index = state.outputs.len() as u32;
                let output: wl_output::WlOutput =
                    globals
                        .registry()
                        .bind(global.name, global.version.min(4), &qh, index);
                if let Some(xdg) = &xdg {
                    xdg.get_xdg_output(&output, &qh, index);
                }
                state.outputs.push(Output {
                    output: Some(output),
                    scale: 1,
                    ..Output::default()
                });
            }
        }
        queue.roundtrip(&mut state)?;
        queue.roundtrip(&mut state)?;
        if state.outputs.is_empty() {
            bail!("the compositor lists no outputs");
        }
        let script = exclude_from_capture();
        tracing::info!(
            "agent marks through the layer shell, {}",
            if script.is_some() {
                "left out of KWin's screencasts"
            } else {
                "which this compositor shows in its screencasts"
            }
        );
        Ok(Self {
            queue,
            qh,
            state,
            compositor,
            shm,
            layers,
            _seat: seat,
            script,
        })
    }

    fn try_put(
        &mut self,
        slot: Slot,
        l: &Located,
        rect: Rect,
        pixels: &Pixmap,
        clickable: bool,
    ) -> anyhow::Result<()> {
        let o = l.screen;
        if self
            .state
            .surfaces
            .get(&slot)
            .is_some_and(|s| s.output != o)
        {
            self.remove(slot);
        }
        let output = self
            .state
            .outputs
            .get(o as usize)
            .context("no such output")?;
        let (ox, oy, _, _) = output.logical.context("no place for the output")?;
        let scale = output.scale.max(1);
        let wl_output = output.output.clone();
        if !self.state.surfaces.contains_key(&slot) {
            let surface = self.compositor.create_surface(&self.qh, ());
            if !clickable {
                let region = self.compositor.create_region(&self.qh, ());
                surface.set_input_region(Some(&region));
                region.destroy();
            }
            let layer = self.layers.get_layer_surface(
                &surface,
                wl_output.as_ref(),
                zwlr_layer_shell_v1::Layer::Overlay,
                "pace-remote-agent-mark".to_owned(),
                &self.qh,
                slot,
            );
            layer.set_anchor(
                zwlr_layer_surface_v1::Anchor::Top | zwlr_layer_surface_v1::Anchor::Left,
            );
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
            layer.set_size(rect.w as u32, rect.h as u32);
            layer.set_margin(rect.y - oy, 0, 0, rect.x - ox);
            surface.commit();
            self.state.surfaces.insert(
                slot,
                Surface {
                    surface,
                    layer,
                    buffer: None,
                    configured: false,
                    output: o,
                },
            );
            self.queue.roundtrip(&mut self.state)?;
        }
        let s = self.state.surfaces.get_mut(&slot).context("no surface")?;
        if !s.configured {
            bail!("the compositor has not placed the surface");
        }
        s.layer.set_size(rect.w as u32, rect.h as u32);
        s.layer.set_margin(rect.y - oy, 0, 0, rect.x - ox);
        // The pixels, at the output's scale: premultiplied ARGB, which in
        // memory is B, G, R, A.
        let (w, h) = (pixels.width() as i32, pixels.height() as i32);
        let size = (w * h * 4) as usize;
        // SAFETY: memfd_create takes a NUL-terminated name and returns a
        // new descriptor or -1, which is checked.
        let raw = unsafe { libc::memfd_create(c"pace-remote-mark".as_ptr(), libc::MFD_CLOEXEC) };
        if raw < 0 {
            bail!(
                "cannot make memory for the mark: {}",
                std::io::Error::last_os_error()
            );
        }
        // SAFETY: `raw` is a new descriptor nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let file = std::fs::File::from(fd);
        let mut bytes = Vec::with_capacity(size);
        for p in pixels.data().as_chunks::<4>().0 {
            bytes.extend([p[2], p[1], p[0], p[3]]);
        }
        std::io::Write::write_all(&mut &file, &bytes)?;
        let pool = self
            .shm
            .create_pool(file.as_fd(), size as i32, &self.qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, &self.qh, ());
        pool.destroy();
        s.surface.set_buffer_scale(scale);
        s.surface.attach(Some(&buffer), 0, 0);
        s.surface.damage_buffer(0, 0, w, h);
        s.surface.commit();
        if let Some(old) = s.buffer.replace(buffer) {
            old.destroy();
        }
        self.queue.flush()?;
        Ok(())
    }
}

impl Backend for Marks {
    fn locate(&mut self, monitor: &Monitor) -> Option<Located> {
        let _ = self.queue.dispatch_pending(&mut self.state);
        let outputs = &self.state.outputs;
        let found = outputs
            .iter()
            .position(|o| o.name.as_deref() == Some(monitor.id.as_str()))
            .or_else(|| {
                let a = monitor.arranged?;
                outputs
                    .iter()
                    .position(|o| o.logical.is_some_and(|(x, y, _, _)| x == a.x && y == a.y))
            })
            .or_else(|| {
                outputs.iter().position(|o| {
                    o.mode == (monitor.width as i32, monitor.height as i32)
                        || o.mode == (monitor.height as i32, monitor.width as i32)
                })
            })?;
        let o = &outputs[found];
        let (x, y, w, h) = o.logical?;
        Some(Located {
            screen: found as u32,
            x: f64::from(x),
            y: f64::from(y),
            w: f64::from(w),
            h: f64::from(h),
            art: 1.0,
            buffer: f64::from(o.scale.max(1)),
        })
    }

    fn put(&mut self, slot: Slot, located: &Located, rect: Rect, pixels: &Pixmap, clickable: bool) {
        if let Err(e) = self.try_put(slot, located, rect, pixels, clickable) {
            tracing::debug!("cannot draw a piece of the agent's mark: {e:#}");
        }
    }

    fn remove(&mut self, slot: Slot) {
        if let Some(s) = self.state.surfaces.remove(&slot) {
            s.layer.destroy();
            s.surface.destroy();
            if let Some(b) = s.buffer {
                b.destroy();
            }
            let _ = self.queue.flush();
        }
    }

    fn heard(&mut self) -> Vec<Heard> {
        let _ = self.queue.flush();
        if let Some(guard) = self.queue.prepare_read() {
            use std::os::fd::AsRawFd;
            let mut fd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd for the live connection; no wait.
            if unsafe { libc::poll(&mut fd, 1, 0) } > 0 {
                let _ = guard.read();
            }
        }
        let _ = self.queue.dispatch_pending(&mut self.state);
        std::mem::take(&mut self.state.heard)
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        let slots: Vec<Slot> = self.state.surfaces.keys().copied().collect();
        for slot in slots {
            self.remove(slot);
        }
        if let Some(name) = &self.script {
            unload_script(name);
        }
    }
}

// ---------------------------------------------------------------------
// KWin's Exclude From Capture.

const SCRIPT: &str = r#"
function mark(w) {
    if (w && w.pid === PID) {
        w.excludeFromCapture = true;
    }
}
workspace.windowList().forEach(mark);
workspace.windowAdded.connect(mark);
"#;

/// Has KWin leave this process's windows out of every screencast, where
/// the desktop is KDE Plasma. The script's name, to unload it.
fn exclude_from_capture() -> Option<String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if !desktop.split(':').any(|d| d.eq_ignore_ascii_case("KDE")) {
        return None;
    }
    let pid = std::process::id();
    let name = format!("pace-remote-agent-mark-{pid}");
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from)?;
    let path = dir.join(format!("{name}.js"));
    std::fs::write(&path, SCRIPT.replace("PID", &pid.to_string())).ok()?;
    let loaded = (|| -> anyhow::Result<()> {
        let bus = zbus::blocking::Connection::session()?;
        let reply = bus.call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            "loadScript",
            &(path.to_string_lossy().as_ref(), name.as_str()),
        )?;
        let id: i32 = reply.body().deserialize()?;
        if id < 0 {
            bail!("KWin would not load the script");
        }
        // KWin 6 names a script's object by its number.
        let object = format!("/Scripting/Script{id}");
        let run = bus.call_method(
            Some("org.kde.KWin"),
            object.as_str(),
            Some("org.kde.kwin.Script"),
            "run",
            &(),
        );
        if run.is_err() {
            bus.call_method(
                Some("org.kde.KWin"),
                "/Scripting",
                Some("org.kde.kwin.Scripting"),
                "start",
                &(),
            )?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&path);
    match loaded {
        Ok(()) => Some(name),
        Err(e) => {
            tracing::warn!("KWin can't leave the agent's mark out of screencasts: {e:#}");
            None
        }
    }
}

fn unload_script(name: &str) {
    if let Ok(bus) = zbus::blocking::Connection::session() {
        let _ = bus.call_method(
            Some("org.kde.KWin"),
            "/Scripting",
            Some("org.kde.kwin.Scripting"),
            "unloadScript",
            &(name,),
        );
    }
}

// ---------------------------------------------------------------------
// Events.

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*index as usize) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => o.name = Some(name),
            wl_output::Event::Scale { factor } => o.scale = factor,
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                if let WEnum::Value(f) = flags
                    && f.contains(wl_output::Mode::Current)
                {
                    o.mode = (width, height);
                    if o.logical.is_none() {
                        let s = o.scale.max(1);
                        o.logical = Some((0, 0, width / s, height / s));
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*index as usize) else {
            return;
        };
        let (x, y, w, h) = o.logical.unwrap_or_default();
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.logical = Some((x, y, w, h)),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical = Some((x, y, width, height))
            }
            zxdg_output_v1::Event::Name { name } => {
                o.name.get_or_insert(name);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, Slot> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        slot: &Slot,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure { serial, .. } => {
                layer.ack_configure(serial);
                if let Some(s) = state.surfaces.get_mut(slot) {
                    s.configured = true;
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(s) = state.surfaces.get_mut(slot) {
                    s.configured = false;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = event
            && c.contains(wl_seat::Capability::Pointer)
        {
            seat.get_pointer(qh, ());
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let chip_of = |state: &Self, surface: &wl_surface::WlSurface| {
            state
                .surfaces
                .iter()
                .find(|(slot, s)| s.surface == *surface && slot.kind == Kind::Chip)
                .map(|(slot, _)| *slot)
        };
        match event {
            wl_pointer::Event::Enter {
                surface,
                surface_x,
                surface_y,
                ..
            } => {
                state.over = chip_of(state, &surface).map(|slot| (slot, surface_x, surface_y));
                state.down = false;
                if let Some((slot, x, y)) = state.over {
                    state.heard.push(Heard::Pointer {
                        slot,
                        x,
                        y,
                        down: false,
                    });
                }
            }
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Some((slot, x, y)) = state.over.as_mut() {
                    (*x, *y) = (surface_x, surface_y);
                    state.heard.push(Heard::Pointer {
                        slot: *slot,
                        x: *x,
                        y: *y,
                        down: state.down,
                    });
                }
            }
            wl_pointer::Event::Button {
                button: 0x110,
                state: pressed,
                ..
            } => {
                let down = matches!(pressed, WEnum::Value(wl_pointer::ButtonState::Pressed));
                if let Some((slot, x, y)) = state.over {
                    state.heard.push(if down {
                        Heard::Pointer {
                            slot,
                            x,
                            y,
                            down: true,
                        }
                    } else {
                        Heard::Release { slot, x, y }
                    });
                }
                state.down = down;
            }
            wl_pointer::Event::Leave { .. } => {
                if let Some((slot, _, _)) = state.over.take() {
                    state.heard.push(Heard::Left { slot });
                }
            }
            _ => {}
        }
    }
}

macro_rules! ignore {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

ignore!(
    wl_compositor::WlCompositor,
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    wl_surface::WlSurface,
    wl_region::WlRegion,
    zwlr_layer_shell_v1::ZwlrLayerShellV1,
    zxdg_output_manager_v1::ZxdgOutputManagerV1
);
