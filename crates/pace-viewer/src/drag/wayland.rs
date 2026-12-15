//! A drag source on Wayland: `wl_data_device.start_drag`, on the window's
//! own connection (the surface and the press belong to it) with a queue
//! and a thread of its own.
//!
//! A drag must name the serial of the press that started it, and SDL and
//! winit keep theirs to themselves. So this holds a `wl_pointer` of its
//! own, made before any press, which hears the same presses.

use super::{Ended, FETCH_LIMIT, Fetch, finish, uri_list};
use std::{
    ffi::c_void,
    io::Write,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, WEnum,
    backend::{Backend, ObjectId},
    protocol::{
        wl_data_device::{self, WlDataDevice},
        wl_data_device_manager::{DndAction, WlDataDeviceManager},
        wl_data_offer::WlDataOffer,
        wl_data_source::{self, WlDataSource},
        wl_pointer::{self, ButtonState, WlPointer},
        wl_registry::{self, WlRegistry},
        wl_seat::{self, WlSeat},
        wl_surface::WlSurface,
    },
};

const URI_LIST: &str = "text/uri-list";

/// The left button, as Linux numbers it.
const BTN_LEFT: u32 = 0x110;

/// The drag under way.
struct Under {
    source: WlDataSource,
    fetch: Arc<Fetch>,
    tell: mpsc::Sender<Ended>,
    /// A program under the pointer takes `text/uri-list`.
    accepted: bool,
}

#[derive(Default)]
struct State {
    manager: Option<WlDataDeviceManager>,
    seat: Option<WlSeat>,
    pointer: Option<WlPointer>,
    device: Option<WlDataDevice>,
    /// The serial of the left button's latest press.
    press: Arc<Mutex<Option<u32>>>,
    under: Arc<Mutex<Option<Under>>>,
}

/// Drags out of one Wayland window.
pub struct WaylandDrags {
    connection: Connection,
    surface: WlSurface,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    queue: QueueHandle<State>,
    press: Arc<Mutex<Option<u32>>>,
    under: Arc<Mutex<Option<Under>>>,
}

// SAFETY: the proxies and the queue handle are made to be used from any
// thread, and the raw display behind the connection is libwayland's,
// which locks for itself.
unsafe impl Send for WaylandDrags {}
// SAFETY: as above.
unsafe impl Sync for WaylandDrags {}

impl WaylandDrags {
    /// Starts following presses on the window with this display and
    /// surface. `None` where the compositor has no drag and drop.
    ///
    /// # Safety
    /// Both pointers are the window's, and live as long as the program's
    /// connection to the compositor.
    pub unsafe fn start(display: *mut c_void, surface: *mut c_void) -> Option<Arc<Self>> {
        // SAFETY: per the contract; a foreign display is never closed from
        // this side.
        let backend = unsafe { Backend::from_foreign_display(display.cast()) };
        let connection = Connection::from_backend(backend);
        // SAFETY: per the contract, a live `wl_surface` of this display.
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.cast()) }.ok()?;
        let surface = WlSurface::from_id(&connection, id).ok()?;
        let mut queue = connection.new_event_queue::<State>();
        let handle = queue.handle();
        let _registry = connection.display().get_registry(&handle, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).ok()?;
        queue.roundtrip(&mut state).ok()?;
        let manager = state.manager.clone()?;
        let seat = state.seat.clone()?;
        let device = manager.get_data_device(&seat, &handle, ());
        state.device = Some(device.clone());
        let (press, under) = (state.press.clone(), state.under.clone());
        queue.roundtrip(&mut state).ok()?;
        std::thread::Builder::new()
            .name("wayland-drag".into())
            .spawn(move || while queue.blocking_dispatch(&mut state).is_ok() {})
            .ok()?;
        Some(Arc::new(Self {
            connection,
            surface,
            manager,
            device,
            queue: handle,
            press,
            under,
        }))
    }

    /// Starts the drag of the press being held.
    pub fn begin(&self, fetch: Arc<Fetch>, tell: mpsc::Sender<Ended>) -> Result<(), String> {
        let Some(serial) = *self.press.lock().unwrap_or_else(|e| e.into_inner()) else {
            fetch.cancel();
            return Err("the desktop didn't report the press".to_owned());
        };
        let source = self.manager.create_data_source(&self.queue, ());
        source.offer(URI_LIST.to_owned());
        source.set_actions(DndAction::Copy);
        *self.under.lock().unwrap_or_else(|e| e.into_inner()) = Some(Under {
            source: source.clone(),
            fetch,
            tell,
            accepted: false,
        });
        self.device
            .start_drag(Some(&source), &self.surface, None, serial);
        self.connection
            .flush()
            .map_err(|e| format!("the desktop went away: {e}"))
    }
}

/// How often a blank line goes to a program waiting for the list.
const STILL_COMING: Duration = Duration::from_millis(250);

/// Writes the list of the drag's files to a program that dropped it, once
/// they are all here.
///
/// The compositor ends a drag at the drop, whatever the source would
/// rather, and the program that took it reads the list at once. Some give
/// up when nothing comes for a while: a Qt program after one second, which
/// made a large file dropped while still coming land as nothing. So until
/// the files are here, a blank line goes every quarter second. Readers of
/// `text/uri-list` skip blank lines (Qt, GLib and Chromium alike), so each
/// takes only the list that follows, and none sees a file half written:
/// the list names the files only once they are whole.
fn send_when_here(fetch: &Fetch, mut pipe: std::fs::File) {
    let started = Instant::now();
    loop {
        match fetch.landed_within(STILL_COMING) {
            Some(Ok(paths)) => {
                let _ = pipe.write_all(uri_list(&paths).as_bytes());
                return;
            }
            // Nothing to give: the program's read ends with an empty list.
            Some(Err(_)) => return,
            None if started.elapsed() >= FETCH_LIMIT => return,
            None => {
                // The program stopped reading: it took nothing.
                if pipe.write_all(b"\r\n").is_err() {
                    return;
                }
            }
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_data_device_manager" => {
                    state.manager = Some(registry.bind(name, version.min(3), handle, ()));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(5), handle, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
            && caps.contains(wl_seat::Capability::Pointer)
            && state.pointer.is_none()
        {
            state.pointer = Some(seat.get_pointer(handle, ()));
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button {
            serial,
            button: BTN_LEFT,
            state: WEnum::Value(ButtonState::Pressed),
            ..
        } = event
        {
            *state.press.lock().unwrap_or_else(|e| e.into_inner()) = Some(serial);
        }
    }
}

impl Dispatch<WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDeviceManager,
        _: <WlDataDeviceManager as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Offers of other programs' copies and drags are not for this
        // queue's business.
        if let wl_data_device::Event::DataOffer { id } = event {
            id.destroy();
        }
    }

    wayland_client::event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ()),
    ]);
}

impl Dispatch<WlDataOffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlDataOffer,
        _: <WlDataOffer as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(
        state: &mut Self,
        source: &WlDataSource,
        event: wl_data_source::Event,
        _: &(),
        connection: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut under = state.under.lock().unwrap_or_else(|e| e.into_inner());
        let Some(drag) = under.as_mut().filter(|d| d.source == *source) else {
            return;
        };
        match event {
            wl_data_source::Event::Target { mime_type } => drag.accepted = mime_type.is_some(),
            wl_data_source::Event::Send { fd, .. } => {
                let fetch = drag.fetch.clone();
                // On a thread of its own: the files may still be coming,
                // and this queue has other things to hear meanwhile.
                let _ = std::thread::Builder::new()
                    .name("drag-send".into())
                    .spawn(move || send_when_here(&fetch, std::fs::File::from(fd)));
            }
            wl_data_source::Event::DndFinished => {
                if let Some(drag) = under.take() {
                    drag.source.destroy();
                    let _ = drag.tell.send(match drag.fetch.failure() {
                        Some(why) => {
                            drag.fetch.cancel();
                            Ended::Failed(why)
                        }
                        None => finish(&drag.fetch, true),
                    });
                    let _ = connection.flush();
                }
            }
            wl_data_source::Event::Cancelled => {
                if let Some(drag) = under.take() {
                    drag.source.destroy();
                    let _ = drag.tell.send(finish(&drag.fetch, false));
                    let _ = connection.flush();
                }
            }
            _ => {}
        }
    }
}
