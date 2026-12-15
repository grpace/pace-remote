//! Files dropped on the window under Wayland.
//!
//! winit takes dropped files on X11, Windows and macOS, and none under
//! Wayland. So the app asks the compositor itself: a `wl_data_device` of
//! its own, on winit's connection to the compositor (the window is
//! winit's surface on it) but with a queue of its own, read on a thread
//! of its own. It accepts a drag that carries `text/uri-list` (what file
//! managers offer for files), and hands what it hears to egui as hovered
//! and dropped files ([`Drops::feed`]), where the rest of the app already
//! looks for them.

use eframe::egui;
use pace_network::lock::Locked;
use std::{
    io::Read,
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, event_created_child,
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{self, DndAction, WlDataDeviceManager},
        wl_data_offer::{self, WlDataOffer},
        wl_registry::{self, WlRegistry},
        wl_seat::WlSeat,
    },
};

/// The one kind of data taken: a list of `file://` URIs, one a line.
const URI_LIST: &str = "text/uri-list";

/// What the window hears of drags, for egui.
#[derive(Default)]
struct Heard {
    /// A drag that carries files is over the window.
    hovering: bool,
    /// Files dropped and not yet given to egui.
    dropped: Vec<PathBuf>,
}

/// Dropped files under Wayland, read on a thread of their own.
pub struct Drops {
    heard: Arc<Mutex<Heard>>,
}

impl Drops {
    /// Starts listening when the window is on Wayland; `None` elsewhere
    /// (winit takes them there) or when the compositor offers no drag and
    /// drop.
    pub fn start(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        let RawDisplayHandle::Wayland(handle) = cc.display_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: the display is winit's live connection, which outlives
        // the app (it is closed after the app is dropped, and this thread
        // only ever blocks on it); a foreign display is never closed by
        // this side.
        let backend = unsafe {
            wayland_backend::client::Backend::from_foreign_display(handle.display.as_ptr().cast())
        };
        let connection = Connection::from_backend(backend);
        let heard = Arc::new(Mutex::new(Heard::default()));
        let mut state = State {
            connection: connection.clone(),
            ctx: cc.egui_ctx.clone(),
            heard: heard.clone(),
            manager: None,
            seats: Vec::new(),
            offer: None,
        };
        let mut queue = connection.new_event_queue::<State>();
        let _registry = connection.display().get_registry(&queue.handle(), ());
        if let Err(e) = queue.roundtrip(&mut state) {
            tracing::warn!("files dropped on the window will not arrive: {e}");
            return None;
        }
        if state.manager.is_none() {
            tracing::info!(
                "the compositor offers no drag and drop: files dropped on the window will not arrive"
            );
            return None;
        }
        let started = std::thread::Builder::new()
            .name("wayland-drop".into())
            .spawn(move || {
                // Ends with the connection, when the app closes.
                while queue.blocking_dispatch(&mut state).is_ok() {}
            });
        if let Err(e) = started {
            tracing::warn!("files dropped on the window will not arrive: {e}");
            return None;
        }
        Some(Self { heard })
    }

    /// Adds what was heard since the last frame to egui's input: a hovered
    /// file while a drag of files is over the window, and the files dropped.
    pub fn feed(&self, raw: &mut egui::RawInput) {
        let mut heard = self.heard.locked();
        if heard.hovering {
            raw.hovered_files.push(egui::HoveredFile {
                mime: URI_LIST.into(),
                ..Default::default()
            });
        }
        raw.dropped_files.extend(
            heard
                .dropped
                .drain(..)
                .map(|path| Arc::new(Dropped(path)) as egui::DroppedFileHandle),
        );
    }
}

/// A file dropped here, for egui.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

struct State {
    connection: Connection,
    ctx: egui::Context,
    heard: Arc<Mutex<Heard>>,
    manager: Option<WlDataDeviceManager>,
    seats: Vec<WlSeat>,
    /// The drag over the window now, when it carries files.
    offer: Option<WlDataOffer>,
}

impl State {
    /// A data device for each seat, once there is a manager to ask.
    fn devices(&mut self, qh: &QueueHandle<Self>) {
        if let Some(manager) = &self.manager {
            for seat in self.seats.drain(..) {
                manager.get_data_device(&seat, qh, ());
            }
        }
    }

    fn hovering(&self, on: bool) {
        self.heard.locked().hovering = on;
        self.ctx.request_repaint();
    }
}

/// The types a drag or the clipboard offers, as the offer lists them.
#[derive(Default)]
struct Types(Mutex<Vec<String>>);

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" => state
                    .seats
                    .push(registry.bind(name, version.min(5), qh, ())),
                // 3 has the drop's actions and its finish.
                "wl_data_device_manager" if state.manager.is_none() => {
                    state.manager = Some(registry.bind(name, version.min(3), qh, ()))
                }
                _ => return,
            }
            state.devices(qh);
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_device::Event::Enter { serial, id, .. } => {
                if let Some(old) = state.offer.take() {
                    old.destroy();
                }
                let Some(offer) = id else { return };
                let files = offer
                    .data::<Types>()
                    .is_some_and(|t| t.0.locked().iter().any(|m| m == URI_LIST));
                if !files {
                    // Not files: refused, so the drag shows it cannot land.
                    offer.accept(serial, None);
                    offer.destroy();
                    return;
                }
                offer.accept(serial, Some(URI_LIST.into()));
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                state.offer = Some(offer);
                state.hovering(true);
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = state.offer.take() {
                    offer.destroy();
                    state.hovering(false);
                }
            }
            wl_data_device::Event::Drop => {
                if let Some(offer) = state.offer.take() {
                    receive(state, offer);
                }
            }
            // The clipboard's offers come here too: the clipboard's own
            // device takes them, so this one lets them go at once.
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Types::default()),
    ]);
}

impl Dispatch<WlDataOffer, Types> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        event: wl_data_offer::Event,
        types: &Types,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_data_offer::Event::Offer { mime_type } = event {
            types.0.locked().push(mime_type);
        }
    }
}

/// Reads the dropped list on a thread of its own: the other side writes it
/// only after this asks, and this thread must go on dispatching meanwhile.
fn receive(state: &State, offer: WlDataOffer) {
    let (connection, heard, ctx) = (
        state.connection.clone(),
        state.heard.clone(),
        state.ctx.clone(),
    );
    let read = move || -> std::io::Result<Vec<PathBuf>> {
        let (mut reader, writer) = std::io::pipe()?;
        offer.receive(URI_LIST.into(), std::os::fd::AsFd::as_fd(&writer));
        connection.flush().map_err(std::io::Error::other)?;
        // Ours closed, so the read ends when the other side's write does.
        drop(writer);
        let mut list = String::new();
        reader.read_to_string(&mut list)?;
        if offer.version() >= 3 {
            offer.finish();
        }
        offer.destroy();
        let _ = connection.flush();
        Ok(paths(&list))
    };
    let spawned = std::thread::Builder::new()
        .name("wayland-drop-read".into())
        .spawn(move || {
            let paths = read().unwrap_or_else(|e| {
                tracing::warn!("the dropped files could not be read: {e}");
                Vec::new()
            });
            let mut heard = heard.locked();
            heard.hovering = false;
            heard.dropped.extend(paths);
            drop(heard);
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        tracing::warn!("the dropped files could not be read: {e}");
        state.hovering(false);
    }
}

/// The local paths in a `text/uri-list`: `file://` URIs, one a line, with
/// `#` lines as comments. A file on another host is left out.
fn paths(list: &str) -> Vec<PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| uri.strip_prefix("file://"))
        // `file:///path` or `file://localhost/path`.
        .filter_map(|rest| rest.find('/').map(|at| (&rest[..at], &rest[at..])))
        .filter(|(host, _)| host.is_empty() || *host == "localhost")
        .map(|(_, path)| PathBuf::from(std::ffi::OsString::from_vec(unescape(path))))
        .collect()
}

/// Undoes a URI's percent escapes, byte by byte (a path need not be
/// UTF-8).
fn unescape(path: &str) -> Vec<u8> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: Option<&u8>| b.and_then(|&b| (b as char).to_digit(16));
        match (bytes[i], hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    out
}
