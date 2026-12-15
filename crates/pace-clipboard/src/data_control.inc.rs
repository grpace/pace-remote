use super::{MINE, PNG, TEXT};
use crate::{Board, Promised};
use anyhow::{Context, bail};
use pace_protocol::share::{Clip, ClipKind, MAX_CLIPBOARD, NotCarried};
use std::{
    collections::HashMap,
    io::{Read, Write},
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    sync::Arc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::ObjectId,
    event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};

/// How long a program that copied may take to hand over its content.
const READ_TIMEOUT: Duration = Duration::from_secs(3);

/// What this program holds on the clipboard.
#[derive(Clone)]
enum Own {
    Full(Arc<Clip>),
    Claim(Arc<Promised>),
}

#[derive(Default)]
struct State {
    /// Types of each offer as they are announced.
    announced: HashMap<ObjectId, Vec<String>>,
    /// What the clipboard holds now, unless it is empty.
    current: Option<(Offer, Vec<String>)>,
    /// What this program put there, while it is still there.
    own: Option<(Source, Own)>,
    changed: bool,
    finished: bool,
}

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

impl Dispatch<Manager, ()> for State {
    fn event(
        _: &mut Self,
        _: &Manager,
        _: manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<Device, ()> for State {
    fn event(
        state: &mut Self,
        _: &Device,
        event: device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            device::Event::DataOffer { id } => {
                state.announced.insert(id.id(), Vec::new());
            }
            device::Event::Selection { id } => {
                if let Some((old, _)) = state.current.take() {
                    old.destroy();
                }
                match id {
                    Some(new) => {
                        let types = state.announced.remove(&new.id()).unwrap_or_default();
                        if !types.iter().any(|t| t == MINE) {
                            state.changed = true;
                        }
                        state.current = Some((new, types));
                    }
                    None => state.changed = true,
                }
            }
            // The middle-click selection is left alone.
            device::Event::PrimarySelection { id: Some(other) } => {
                state.announced.remove(&other.id());
                other.destroy();
            }
            device::Event::Finished => state.finished = true,
            _ => {}
        }
    }

    event_created_child!(State, Device, [
        device::EVT_DATA_OFFER_OPCODE => (Offer, ()),
    ]);
}

impl Dispatch<Offer, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &Offer,
        event: offer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let offer::Event::Offer { mime_type } = event {
            state
                .announced
                .entry(proxy.id())
                .or_default()
                .push(mime_type);
        }
    }
}

impl Dispatch<Source, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &Source,
        event: source::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            source::Event::Send { mime_type, fd } => {
                let Some((_, own)) = state.own.as_ref().filter(|(s, _)| s == proxy) else {
                    return;
                };
                let own = own.clone();
                // On a thread of its own: a program that reads slowly, or
                // a claim still to be fetched, must not hold up the
                // clipboard.
                let _ = std::thread::Builder::new()
                    .name("clipboard-send".into())
                    .spawn(move || {
                        let kind = if mime_type == PNG {
                            ClipKind::Png
                        } else {
                            ClipKind::Text
                        };
                        let mut file = std::fs::File::from(fd);
                        // A failed fetch closes the pipe with nothing in it.
                        let _ = match own {
                            Own::Full(clip) => file.write_all(clip.bytes(kind).unwrap_or_default()),
                            Own::Claim(promised) => match promised.get(kind) {
                                Ok(bytes) => file.write_all(&bytes),
                                Err(_) => Ok(()),
                            },
                        };
                    });
            }
            source::Event::Cancelled => {
                proxy.destroy();
                if state.own.as_ref().is_some_and(|(s, _)| s == proxy) {
                    state.own = None;
                }
            }
            _ => {}
        }
    }
}

pub struct DataControl {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    manager: Manager,
    device: Device,
}

impl DataControl {
    /// Reads one type of what is on the clipboard. `Err` carries the size
    /// when it is over the limit.
    fn fetch(
        &mut self,
        from: &Offer,
        mime: &str,
    ) -> anyhow::Result<Result<Vec<u8>, u64>> {
        let mut fds = [0; 2];
        // SAFETY: `fds` has room for the two descriptors, owned just below.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            bail!("cannot make a pipe for the clipboard");
        }
        // SAFETY: both were just returned by pipe2 and are owned once.
        let (read_end, write_end) =
            unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        from.receive(mime.to_owned(), write_end.as_fd());
        self.conn.flush().context("the compositor went away")?;
        drop(write_end);
        let raw = read_end.as_raw_fd();
        let mut file = std::fs::File::from(read_end);
        let deadline = Instant::now() + READ_TIMEOUT;
        let (mut data, mut chunk) = (Vec::new(), vec![0u8; 64 * 1024]);
        loop {
            match file.read(&mut chunk) {
                Ok(0) => return Ok(Ok(data)),
                Ok(n) => {
                    data.extend_from_slice(&chunk[..n]);
                    if data.len() as u64 > MAX_CLIPBOARD {
                        return Ok(Err(data.len() as u64));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        bail!("the program that copied did not hand over its content");
                    }
                    let mut fd = libc::pollfd {
                        fd: raw,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    // SAFETY: one valid pollfd for the pipe `file` holds open.
                    unsafe { libc::poll(&mut fd, 1, left.as_millis().min(250) as i32) };
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e).context("cannot read the clipboard"),
            }
        }
    }
}

impl DataControl {
    /// Opens the clipboard of the compositor `WAYLAND_DISPLAY` names.
    pub fn connect() -> anyhow::Result<Self> {
        let conn = Connection::connect_to_env().context("cannot reach the Wayland compositor")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, 1..=5, ())
            .context("the compositor has no seat")?;
        let manager: Manager = globals
            .bind(&qh, 1..=Manager::interface().version.min(2), ())
            .context("the compositor has no data-control")?;
        let device = manager.get_data_device(&seat, &qh, ());
        let mut state = State::default();
        queue.roundtrip(&mut state)?;
        // What was on the clipboard before is not news.
        state.changed = false;
        Ok(Self {
            conn,
            queue,
            state,
            manager,
            device,
        })
    }

    /// Offers what `kinds` hold and takes the clipboard for `own`.
    fn own(&mut self, text: bool, png: bool, own: Own) -> anyhow::Result<()> {
        let qh = self.queue.handle();
        let new = self.manager.create_data_source(&qh, ());
        new.offer(MINE.to_owned());
        if text {
            for mime in TEXT {
                new.offer(mime.to_owned());
            }
        }
        if png {
            new.offer(PNG.to_owned());
        }
        self.device.set_selection(Some(&new));
        self.state.own = Some((new, own));
        // Answered only after the compositor has handled the selection, so
        // a paste pressed once this returns gets this content.
        self.queue
            .roundtrip(&mut self.state)
            .context("the compositor went away")?;
        Ok(())
    }
}

impl Board for DataControl {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        self.queue.flush().context("the compositor went away")?;
        if let Some(guard) = self.queue.prepare_read() {
            let mut fd = libc::pollfd {
                fd: guard.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd for the live connection's descriptor.
            if unsafe { libc::poll(&mut fd, 1, timeout.as_millis() as i32) } > 0 {
                guard.read().context("the compositor went away")?;
            }
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .context("the compositor went away")?;
        if self.state.finished {
            bail!("the compositor ended the clipboard connection");
        }
        Ok(std::mem::take(&mut self.state.changed))
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        let Some((from, types)) = self.state.current.clone() else {
            return Ok(Clip::default());
        };
        if types.iter().any(|t| t == MINE)
            && let Some((_, own)) = &self.state.own
        {
            // A claim's content is not read to be offered back.
            return Ok(match own {
                Own::Full(clip) => (**clip).clone(),
                Own::Claim(_) => Clip::default(),
            });
        }
        let mut clip = Clip::default();
        if let Some(mime) = TEXT.iter().find(|m| types.iter().any(|t| t == *m)) {
            match self.fetch(&from, mime)? {
                Ok(bytes) => clip.text = String::from_utf8(bytes).ok(),
                Err(size) => {
                    clip.withheld = Some(NotCarried::TooLarge {
                        kind: ClipKind::Text,
                        size,
                    });
                }
            }
        }
        if types.iter().any(|t| t == PNG) {
            match self.fetch(&from, PNG)? {
                Ok(bytes) => clip.png = Some(bytes),
                Err(size) => {
                    clip.withheld = Some(NotCarried::TooLarge {
                        kind: ClipKind::Png,
                        size,
                    });
                }
            }
        }
        Ok(clip.within_limits())
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        if clip.is_empty() {
            self.state.own = None;
            self.device.set_selection(None);
            self.queue
                .roundtrip(&mut self.state)
                .context("the compositor went away")?;
            return Ok(());
        }
        let (text, png) = (clip.text.is_some(), clip.png.is_some());
        self.own(text, png, Own::Full(Arc::new(clip)))
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        let (text, png) = (promised.has(ClipKind::Text), promised.has(ClipKind::Png));
        self.own(text, png, Own::Claim(promised))
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        matches!(&self.state.own, Some((_, Own::Claim(p))) if Arc::ptr_eq(p, promised))
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        if self.holds(promised) {
            self.state.own = None;
            self.device.set_selection(None);
            self.queue
                .roundtrip(&mut self.state)
                .context("the compositor went away")?;
        }
        Ok(())
    }
}
