//! Reading a wlroots compositor's outputs with `wlr-screencopy`, on a
//! thread of its own.
//!
//! A frame is a handshake: the host asks for an output, the compositor says
//! what buffer it needs, the host hands one over, and the compositor copies
//! into it at its next refresh. Until the buffer is handed over nothing can
//! be copied, so whoever answers has to answer at once: left to the thread
//! that encodes, the answer waited for a frame to be encoded and for the
//! next one's slot, the copy missed a refresh, and the screen was read at
//! half its rate. So the Wayland connection lives on a thread that does
//! nothing else ([`read`]), and an output always has a request on its way.
//!
//! **Buffers.** Each output has up to three in shared memory: one the
//! compositor writes, the newest complete picture ([`Shot`]), and one the
//! capture is drawing from. Every copy is of the whole output, so the
//! newest picture is whole whatever came before it; the damage of pictures
//! nobody took is added to it. Nothing is allocated per frame: the buffers
//! go round, and damage is a list of fixed length.
//!
//! **A still screen costs nothing.** After the first picture a copy waits
//! for damage, and the thread sleeps until the compositor speaks. Nor is a
//! screen read for nobody: a picture left unread for [`UNREAD_MOST`] (a
//! monitor not shown, a picture nobody views) ends the asking until it is
//! taken, and a screen that refreshes much faster than the stream is read
//! at the stream's pace ([`Reader::pace`]).

use super::{Failure, direct::local};
use crate::platform::Rect;
use anyhow::bail;
use std::{
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum,
    backend::WaylandError,
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_buffer, wl_callback, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1 as manager,
};

/// How soon an output that refused a frame (it is off) is asked again.
const RETRY: Duration = Duration::from_millis(500);
/// How long a picture may wait to be taken before no more are asked for:
/// longer than a slow network holds the capture, short enough that a
/// screen nobody looks at stops being read at once.
const UNREAD_MOST: Duration = Duration::from_millis(250);

/// One output's shared-memory buffer, reused from frame to frame.
pub struct Shm {
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    map: *mut u8,
    len: usize,
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

// SAFETY: `map` is this value's own mapping, used by one thread at a time,
// whoever owns it: the thread that has the compositor write it, or the
// capture that draws from it.
unsafe impl Send for Shm {}

impl Shm {
    fn new(
        shm: &wl_shm::WlShm,
        (format, width, height, stride): (wl_shm::Format, u32, u32, u32),
        qh: &QueueHandle<State>,
    ) -> anyhow::Result<Self> {
        let len = stride as usize * height as usize;
        // SAFETY: a NUL-terminated name and known flags; the descriptor is
        // owned at once, and the mapping is `len` bytes of a file just
        // sized to `len`, unmapped in `drop`.
        let (fd, map) = unsafe {
            let raw = libc::memfd_create(c"pace-remote-screen".as_ptr(), libc::MFD_CLOEXEC);
            if raw < 0 {
                bail!("cannot make shared memory for the screen");
            }
            let fd = OwnedFd::from_raw_fd(raw);
            if libc::ftruncate(fd.as_raw_fd(), len as libc::off_t) != 0 {
                bail!("cannot size shared memory for the screen");
            }
            let map = libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                fd.as_raw_fd(),
                0,
            );
            if map == libc::MAP_FAILED {
                bail!("cannot map shared memory for the screen");
            }
            (fd, map.cast::<u8>())
        };
        let pool = shm.create_pool(fd.as_fd(), len as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride as i32,
            format,
            qh,
            (),
        );
        Ok(Self {
            pool,
            buffer,
            map,
            len,
            format,
            width,
            height,
            stride,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn stride(&self) -> usize {
        self.stride as usize
    }

    /// Its pixels come red first.
    pub fn red_first(&self) -> bool {
        matches!(
            self.format,
            wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888
        )
    }

    pub fn pixels(&self) -> &[u8] {
        // SAFETY: `map` is `len` readable bytes for as long as `self`; the
        // compositor writes only between a copy request and its answer, and
        // this is read after the answer.
        unsafe { std::slice::from_raw_parts(self.map, self.len) }
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        // SAFETY: the mapping made in `new`, unmapped once.
        unsafe { libc::munmap(self.map.cast(), self.len) };
    }
}

/// The most rectangles a picture's damage is kept in; more are folded
/// into the last.
const RECTS: usize = 16;

/// What changed in a picture since the one the capture took before it.
#[derive(Debug, Clone, Copy)]
pub struct Damage {
    /// Not known, or all of it.
    pub whole: bool,
    rects: [Rect; RECTS],
    len: usize,
}

impl Damage {
    const NONE: Self = Self {
        whole: false,
        rects: [Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        }; RECTS],
        len: 0,
    };

    fn add(&mut self, r: Rect) {
        if let Some(slot) = self.rects.get_mut(self.len) {
            *slot = r;
            self.len += 1;
        } else {
            self.rects[RECTS - 1] = self.rects[RECTS - 1].union(r);
        }
    }

    /// Also what `before` said: the capture never took that picture.
    fn join(&mut self, before: &Self) {
        self.whole |= before.whole;
        for r in before.rects() {
            self.add(*r);
        }
    }

    pub fn rects(&self) -> &[Rect] {
        &self.rects[..self.len]
    }
}

/// One complete picture of an output.
pub struct Shot {
    pub buffer: Shm,
    /// It is stored bottom-up.
    pub y_invert: bool,
    pub damage: Damage,
    /// When the oldest picture it stands for arrived, and when it did.
    since: Instant,
    pub arrived: Instant,
    /// The capture was told it is here.
    told: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No frame asked for; the next may be from this moment on.
    Idle(Instant),
    /// A frame is on its way.
    Waiting,
    /// The compositor refused (the output is off); asked again then.
    Refused(Instant),
}

struct Output {
    global: u32,
    wl: wl_output::WlOutput,
    xdg: zxdg_output_v1::ZxdgOutputV1,
    name: Option<String>,
    description: Option<String>,
    position: (i32, i32),
    size: (i32, i32),
    /// How long the output shows each picture, where it says.
    refresh: Option<Duration>,
    frame: Option<frame::ZwlrScreencopyFrameV1>,
    offer: Option<(wl_shm::Format, u32, u32, u32)>,
    y_invert: bool,
    damage: Damage,
    phase: Phase,
    /// The next frame is copied at once, whole, rather than on damage.
    whole: bool,
    /// The buffer the compositor has.
    writing: Option<Shm>,
    newest: Option<Shot>,
    spare: Vec<Shm>,
    /// The size the capture has for it.
    pixels: Option<(u32, u32)>,
    /// It is in the picture: its changes are the picture's.
    shown: bool,
    /// It is not one of this capture's: never read.
    left_out: bool,
}

impl Output {
    /// Its picture is of a size the capture does not have yet (one whose
    /// place on the desktop is not known waits for that).
    fn held(&self) -> bool {
        !self.left_out
            && self.size.0 > 0
            && self
                .newest
                .as_ref()
                .is_some_and(|s| Some(s.buffer.size()) != self.pixels)
    }
}

/// What the capture reads of an output.
pub struct Seen {
    pub global: u32,
    pub name: Option<String>,
    pub description: Option<String>,
    pub position: (i32, i32),
    pub size: (i32, i32),
    /// The size of its newest picture, or the one the capture has.
    pub pixels: Option<(u32, u32)>,
    /// A picture of it waits to be taken.
    pub fresh: bool,
    pub refused: bool,
}

struct State {
    shm: wl_shm::WlShm,
    xdg: zxdg_output_manager_v1::ZxdgOutputManagerV1,
    manager: manager::ZwlrScreencopyManagerV1,
    outputs: Vec<Output>,
    /// How long the stream takes over a picture.
    interval: Duration,
    /// An output came, went, moved or changed size since [`Reader::look`].
    moved: bool,
    /// The last [`Reader::sync`] answered, and the last asked.
    synced: u32,
    asked: u32,
    stop: bool,
    /// Pictures the compositor finished, for a debug line now and then.
    pub(super) finished: u32,
    /// Why the thread ended.
    failed: Option<String>,
}

impl State {
    fn add_output(
        &mut self,
        registry: &wl_registry::WlRegistry,
        global: u32,
        version: u32,
        qh: &QueueHandle<Self>,
    ) {
        let wl: wl_output::WlOutput = registry.bind(global, version.min(4), qh, global);
        let xdg = self.xdg.get_xdg_output(&wl, qh, global);
        self.outputs.push(Output {
            global,
            wl,
            xdg,
            name: None,
            description: None,
            position: (0, 0),
            size: (0, 0),
            refresh: None,
            frame: None,
            offer: None,
            y_invert: false,
            damage: Damage::NONE,
            phase: Phase::Idle(Instant::now()),
            whole: true,
            writing: None,
            newest: None,
            spare: Vec::with_capacity(2),
            pixels: None,
            shown: true,
            left_out: false,
        });
        self.moved = true;
    }

    fn output(&mut self, global: u32) -> Option<&mut Output> {
        self.outputs.iter_mut().find(|o| o.global == global)
    }

    /// Asks for a frame of every output that has none on the way and may
    /// have one. Returns when the next may be asked, when one waits for
    /// its time.
    fn ask(&mut self, qh: &QueueHandle<Self>) -> Option<Instant> {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        for o in &mut self.outputs {
            let (Phase::Idle(at) | Phase::Refused(at)) = o.phase else {
                continue;
            };
            // Taking the picture wakes the thread.
            let unread = o
                .newest
                .as_ref()
                .is_some_and(|s| now.saturating_duration_since(s.since) >= UNREAD_MOST);
            if o.left_out || unread {
                continue;
            }
            if at > now {
                next = Some(next.map_or(at, |n| n.min(at)));
                continue;
            }
            o.offer = None;
            o.y_invert = false;
            o.damage = Damage::NONE;
            o.phase = Phase::Waiting;
            o.frame = Some(self.manager.capture_output(1, &o.wl, qh, o.global));
        }
        next
    }

    /// Output `o`'s frame is complete: it is the newest picture.
    fn complete(o: &mut Output, interval: Duration) {
        if let Some(f) = o.frame.take() {
            f.destroy();
        }
        let now = Instant::now();
        // A screen that refreshes much faster than the stream takes
        // pictures is asked a little later, which reads it about twice
        // for each: the newest is still at most half a picture old, and a
        // 240 Hz screen is not copied 240 times a second.
        let often = o.refresh.is_some_and(|r| r * 3 / 2 < interval);
        o.phase = Phase::Idle(if often { now + interval * 2 / 5 } else { now });
        let Some(buffer) = o.writing.take() else {
            return;
        };
        let mut damage = o.damage;
        damage.whole = o.whole || damage.len == 0 || o.pixels != Some(buffer.size());
        o.whole = false;
        let mut since = now;
        if let Some(old) = o.newest.take() {
            damage.join(&old.damage);
            since = old.since;
            o.spare.push(old.buffer);
        }
        o.newest = Some(Shot {
            buffer,
            y_invert: o.y_invert,
            damage,
            since,
            arrived: now,
            told: false,
        });
    }

    /// The compositor gave no frame of `o`.
    fn refused(o: &mut Output) {
        if let Some(f) = o.frame.take() {
            f.destroy();
        }
        if let Some(b) = o.writing.take() {
            o.spare.push(b);
        }
        o.whole = true;
        o.phase = Phase::Refused(Instant::now() + RETRY);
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
                if let Some(i) = state.outputs.iter().position(|o| o.global == name) {
                    let o = state.outputs.remove(i);
                    if let Some(f) = &o.frame {
                        f.destroy();
                    }
                    o.xdg.destroy();
                    if o.wl.version() >= 3 {
                        o.wl.release();
                    }
                    state.moved = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.output(*global) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => o.name = Some(name),
            wl_output::Event::Description { description } => o.description = Some(description),
            // In thousandths of a hertz; 0 where there is none.
            wl_output::Event::Mode {
                flags: WEnum::Value(flags),
                refresh,
                ..
            } if flags.contains(wl_output::Mode::Current) => {
                o.refresh =
                    (refresh > 0).then(|| Duration::from_nanos(1_000_000_000_000 / refresh as u64));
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
        global: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.output(*global) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } if o.position != (x, y) => {
                o.position = (x, y);
                state.moved = true;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } if o.size != (width, height) => {
                o.size = (width, height);
                state.moved = true;
            }
            zxdg_output_v1::Event::Name { name } => {
                o.name.get_or_insert(name);
            }
            zxdg_output_v1::Event::Description { description } => {
                o.description.get_or_insert(description);
            }
            _ => {}
        }
    }
}

/// Whether frames in this format can be read: four bytes a pixel, blue
/// first or red first.
fn usable(format: wl_shm::Format) -> bool {
    use wl_shm::Format::*;
    matches!(format, Xrgb8888 | Argb8888 | Xbgr8888 | Abgr8888)
}

/// Hands the compositor a buffer for the frame it just described.
fn start_copy(
    shm: &wl_shm::WlShm,
    o: &mut Output,
    proxy: &frame::ZwlrScreencopyFrameV1,
    qh: &QueueHandle<State>,
) {
    let Some(offer) = o.offer else {
        tracing::warn!("the compositor offers the screen in no format this host reads");
        State::refused(o);
        return;
    };
    // Those of another size go.
    o.spare
        .retain(|b| (b.format, b.width, b.height, b.stride) == offer);
    let buffer = match o.spare.pop().map_or_else(|| Shm::new(shm, offer, qh), Ok) {
        Ok(buffer) => buffer,
        Err(e) => {
            tracing::warn!("{e:#}");
            State::refused(o);
            return;
        }
    };
    if o.whole || proxy.version() < 2 {
        o.whole = true;
        proxy.copy(&buffer.buffer);
    } else {
        proxy.copy_with_damage(&buffer.buffer);
    }
    o.writing = Some(buffer);
}

impl Dispatch<frame::ZwlrScreencopyFrameV1, u32> for State {
    fn event(
        state: &mut Self,
        proxy: &frame::ZwlrScreencopyFrameV1,
        event: frame::Event,
        global: &u32,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let (shm, interval) = (state.shm.clone(), state.interval);
        let Some(o) = state.output(*global) else {
            proxy.destroy();
            return;
        };
        if o.frame.as_ref() != Some(proxy) {
            return;
        }
        match event {
            frame::Event::Buffer {
                format: WEnum::Value(format),
                width,
                height,
                stride,
            } => {
                if usable(format) && o.offer.is_none() {
                    o.offer = Some((format, width, height, stride));
                }
                // Before version 3 no `buffer_done` follows.
                if proxy.version() < 3 && o.writing.is_none() {
                    start_copy(&shm, o, proxy, qh);
                }
            }
            frame::Event::BufferDone => start_copy(&shm, o, proxy, qh),
            frame::Event::Flags { flags } => {
                o.y_invert = matches!(
                    flags,
                    WEnum::Value(f) if f.contains(frame::Flags::YInvert)
                );
            }
            frame::Event::Damage {
                x,
                y,
                width,
                height,
            } => o.damage.add(Rect {
                x,
                y,
                width,
                height,
            }),
            frame::Event::Ready { .. } => {
                State::complete(o, interval);
                state.finished = state.finished.wrapping_add(1);
            }
            frame::Event::Failed => State::refused(o),
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        asked: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.synced = *asked;
    }
}

delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(State: manager::ZwlrScreencopyManagerV1);

/// What the thread and the capture share.
struct Shared {
    /// Held for a moment at a time: never while a picture is copied.
    state: Mutex<State>,
    news: Condvar,
    /// Wakes the thread from its wait for the compositor (an eventfd).
    wake: OwnedFd,
    /// An output's picture has a size the capture does not have, or the
    /// outputs changed: read for every frame, so without the lock.
    changed: AtomicBool,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wake(&self) {
        let one = 1u64;
        // SAFETY: eight bytes of a live local to a live eventfd.
        unsafe { libc::write(self.wake.as_raw_fd(), (&raw const one).cast(), 8) };
    }
}

/// The thread: answers the compositor the moment it speaks, and keeps a
/// request on its way for every output.
fn read(queue: &mut EventQueue<State>, shared: &Shared) -> Result<(), String> {
    let gone = |e: &dyn std::fmt::Display| format!("the Wayland compositor went away: {e}");
    let qh = queue.handle();
    loop {
        let next = {
            let mut state = shared.state();
            queue.dispatch_pending(&mut state).map_err(|e| gone(&e))?;
            if state.stop {
                return Ok(());
            }
            if state.moved || state.outputs.iter().any(Output::held) {
                shared.changed.store(true, Ordering::Release);
            }
            state.ask(&qh)
        };
        shared.news.notify_all();
        let full = match queue.flush() {
            Ok(()) => 0,
            // The compositor is behind with reading: when it has room.
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => libc::POLLOUT,
            Err(e) => return Err(gone(&e)),
        };
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let wait = |fd: i32, events| libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let mut fds = [
            wait(guard.connection_fd().as_raw_fd(), libc::POLLIN | full),
            wait(shared.wake.as_raw_fd(), libc::POLLIN),
        ];
        let left = next.map(|at| {
            let left = at.saturating_duration_since(Instant::now());
            libc::timespec {
                tv_sec: left.as_secs() as libc::time_t,
                tv_nsec: left.subsec_nanos() as libc::c_long,
            }
        });
        // SAFETY: two valid pollfds for live descriptors, and a timespec
        // that outlives the call or none.
        unsafe {
            libc::ppoll(
                fds.as_mut_ptr(),
                fds.len() as libc::nfds_t,
                left.as_ref().map_or(std::ptr::null(), |t| t),
                std::ptr::null(),
            )
        };
        if fds[1].revents != 0 {
            let mut count = 0u64;
            // SAFETY: eight bytes into a live local from a live eventfd.
            unsafe { libc::read(shared.wake.as_raw_fd(), (&raw mut count).cast(), 8) };
        }
        if fds[0].revents & !libc::POLLOUT != 0 {
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(gone(&e)),
            }
        }
    }
}

/// The outputs, read on the thread; the capture's end of it.
pub struct Reader {
    conn: Connection,
    qh: QueueHandle<State>,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Reader {
    /// Connects to the compositor in `WAYLAND_DISPLAY`, lists its outputs
    /// and starts reading them.
    pub fn open() -> anyhow::Result<Self> {
        let conn = Connection::connect_to_env()
            .map_err(|e| local(format!("cannot reach the Wayland compositor: {e}")))?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(local)?;
        let qh = queue.handle();
        let manager: manager::ZwlrScreencopyManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|e| local(format!("the compositor has no wlr-screencopy: {e}")))?;
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(local)?;
        let xdg: zxdg_output_manager_v1::ZxdgOutputManagerV1 = globals
            .bind(&qh, 1..=3, ())
            .map_err(|e| local(format!("the compositor has no xdg-output: {e}")))?;
        let mut state = State {
            shm,
            xdg,
            manager,
            outputs: Vec::new(),
            interval: Duration::from_secs(1) / 60,
            moved: false,
            synced: 0,
            asked: 0,
            stop: false,
            finished: 0,
            failed: None,
        };
        for g in globals.contents().clone_list() {
            if g.interface == "wl_output" {
                state.add_output(globals.registry(), g.name, g.version, &qh);
            }
        }
        queue.roundtrip(&mut state).map_err(local)?;
        queue.roundtrip(&mut state).map_err(local)?;
        // SAFETY: a plain call whose descriptor is owned at once.
        let wake = unsafe {
            let raw = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            if raw < 0 {
                bail!("cannot make an eventfd for the screen's thread");
            }
            OwnedFd::from_raw_fd(raw)
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            news: Condvar::new(),
            wake,
            changed: AtomicBool::new(false),
        });
        let thread = {
            let shared = shared.clone();
            std::thread::Builder::new()
                .name("screencopy".into())
                .spawn(move || {
                    pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
                    if let Err(why) = read(&mut queue, &shared) {
                        shared.state().failed = Some(why);
                        shared.news.notify_all();
                    }
                })?
        };
        Ok(Self {
            conn,
            qh,
            shared,
            thread: Some(thread),
        })
    }

    /// Waits until `done` answers, or `until`, looking each time the
    /// thread has taken something from the compositor.
    fn wait<T>(
        &self,
        until: Instant,
        mut done: impl FnMut(&mut State) -> Option<T>,
    ) -> anyhow::Result<Option<T>> {
        let mut state = self.shared.state();
        loop {
            if let Some(why) = &state.failed {
                bail!(Failure(why.clone()));
            }
            if let Some(answer) = done(&mut state) {
                return Ok(Some(answer));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            state = self
                .shared
                .news
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Waits until an output in the picture has one the capture was not
    /// told of, an output changed, or `until`. When one did: when the
    /// newest picture told of arrived, if one was.
    pub fn wait_for_news(&self, until: Instant) -> anyhow::Result<Option<Option<Instant>>> {
        let changed = &self.shared.changed;
        self.wait(until, |state| {
            let mut any = changed.load(Ordering::Acquire);
            let mut arrived: Option<Instant> = None;
            for o in &mut state.outputs {
                if let Some(s) = o.newest.as_mut().filter(|_| o.shown && !o.left_out)
                    && !std::mem::replace(&mut s.told, true)
                {
                    any = true;
                    arrived = Some(arrived.map_or(s.arrived, |a| a.max(s.arrived)));
                }
            }
            any.then_some(arrived)
        })
    }

    /// Waits until `done` is satisfied with the outputs as they are, or
    /// `until`. Whether it was.
    pub fn wait_until(
        &self,
        until: Instant,
        mut done: impl FnMut(&[Seen]) -> bool,
    ) -> anyhow::Result<bool> {
        Ok(self
            .wait(until, |state| done(&seen(state)).then_some(()))?
            .is_some())
    }

    /// Whether an output's picture has a size the capture does not have,
    /// or the outputs changed.
    pub fn changed(&self) -> bool {
        self.shared.changed.load(Ordering::Acquire)
    }

    /// The outputs as they are, for the capture to follow.
    pub fn look(&self) -> Vec<Seen> {
        let mut state = self.shared.state();
        state.moved = false;
        seen(&state)
    }

    /// The capture follows the outputs as `look` gave them: what changed
    /// since is news.
    pub fn followed(&self) {
        let state = self.shared.state();
        let more = state.moved || state.outputs.iter().any(Output::held);
        self.shared.changed.store(more, Ordering::Release);
    }

    /// The capture has output `global` at this size from here on, or
    /// leaves it out (`None`), which is then not read.
    pub fn keep(&self, global: u32, pixels: Option<(u32, u32)>) {
        {
            let mut state = self.shared.state();
            let Some(o) = state.output(global) else {
                return;
            };
            o.left_out = pixels.is_none();
            if pixels.is_some() {
                o.pixels = pixels;
            }
        }
        self.shared.wake();
    }

    /// Whether output `global` is in the picture from here on.
    pub fn show(&self, global: u32, shown: bool) {
        if let Some(o) = self.shared.state().output(global) {
            o.shown = shown;
        }
    }

    /// Takes output `global`'s newest picture, if it has one of the size
    /// the capture knows. Its buffer goes back with [`Reader::give_back`].
    pub fn take(&self, global: u32) -> Option<Shot> {
        let (shot, rested) = {
            let mut state = self.shared.state();
            let o = state.output(global).filter(|o| !o.held())?;
            let shot = o.newest.take()?;
            (shot, o.phase != Phase::Waiting)
        };
        if rested {
            self.shared.wake();
        }
        Some(shot)
    }

    pub fn give_back(&self, global: u32, buffer: Shm) {
        if let Some(o) = self.shared.state().output(global) {
            o.spare.push(buffer);
        }
    }

    /// Asks again for output `name`, whole: a frame already asked for
    /// waits for damage in a size it no longer has.
    pub fn again(&self, name: &str) {
        {
            let mut state = self.shared.state();
            let Some(o) = state
                .outputs
                .iter_mut()
                .find(|o| o.name.as_deref() == Some(name))
            else {
                return;
            };
            if let Some(f) = o.frame.take() {
                f.destroy();
            }
            // The compositor may still write it: never lent again.
            o.writing = None;
            o.whole = true;
            o.phase = Phase::Idle(Instant::now());
        }
        self.shared.wake();
    }

    /// Returns once the compositor has answered everything asked of it,
    /// and what it said is known here.
    pub fn sync(&self, until: Instant) -> anyhow::Result<()> {
        let asked = {
            let mut state = self.shared.state();
            state.asked = state.asked.wrapping_add(1);
            state.asked
        };
        self.conn.display().sync(&self.qh, asked);
        let _ = self.conn.flush();
        self.wait(until, |state| (state.synced == asked).then_some(()))?;
        Ok(())
    }

    /// Pictures the compositor finished since this was last asked.
    pub fn finished(&self) -> u32 {
        std::mem::take(&mut self.shared.state().finished)
    }

    /// The stream takes `fps` pictures a second from here on.
    pub fn pace(&self, fps: u32) {
        self.shared.state().interval = Duration::from_secs(1) / fps.max(1);
    }
}

fn seen(state: &State) -> Vec<Seen> {
    state
        .outputs
        .iter()
        .map(|o| Seen {
            global: o.global,
            name: o.name.clone(),
            description: o.description.clone(),
            position: o.position,
            size: o.size,
            pixels: o.newest.as_ref().map(|s| s.buffer.size()).or(o.pixels),
            fresh: o.newest.is_some(),
            refused: matches!(o.phase, Phase::Refused(_)),
        })
        .collect()
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.state().stop = true;
        self.shared.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = self.conn.flush();
    }
}
