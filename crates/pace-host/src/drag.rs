//! What is being dragged on this desktop, for a viewer whose pointer left
//! the picture with a button held, and handing those files over.
//!
//! Each system shows a drag to outsiders differently:
//!
//! - **X11**: the program dragging owns the `XdndSelection` selection.
//!   Toolkits keep owning it after a drag ends, so an owner counts only if
//!   it took the selection during the press the viewer is still holding,
//!   which XFIXES reports as it happens. Its list of files is then asked
//!   for as a drop target asks, from a tiny window under the pointer.
//! - **macOS**: AppKit puts a drag on the drag pasteboard, whose change
//!   count moves when a drag starts.
//! - **Windows** has no way to ask. What it does have is drop targets: a
//!   tiny window placed under the pointer for a moment is told what is
//!   being dragged over it, like any window (`windows::drag`).
//! - **Wayland** shows a drag only to the window under the pointer, so an
//!   outside program cannot learn of it: the viewer is told so.
//!
//! In a system service all of this happens in a helper in the person's
//! session, which also does the reading, with their rights and no more.
//!
//! Only what the viewer's own press dragged is offered ([`Press`]), and the
//! files of the latest offer are the only ones it can then fetch.

use crate::platform::Screen;
#[cfg(unix)]
use crate::system::remote as service_side;
#[cfg(windows)]
use crate::windows::remote as service_side;
use pace_network::{quinn, share};
use pace_protocol::share::{DragGap, DragItem, MAX_DEPTH, MAX_DRAGGED, Share};
use serde::{Deserialize, Serialize};
use std::{
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

/// How much of a file is read and sent at a time.
const CHUNK: usize = 256 << 10;

/// The most files and folders one fetch walks.
const MOST_ENTRIES: usize = 100_000;

/// The buttons one viewer holds down on this host, and since when.
#[derive(Default)]
pub struct Press(Mutex<(u32, Option<Instant>)>);

impl Press {
    /// A button of this viewer's went down or up.
    pub fn button(&self, button: u8, down: bool) {
        let mut press = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let bit = 1u32 << (button & 31);
        let was = press.0;
        if down {
            press.0 |= bit;
        } else {
            press.0 &= !bit;
        }
        if was == 0 && press.0 != 0 {
            press.1 = Some(Instant::now());
        } else if press.0 == 0 {
            press.1 = None;
        }
    }

    /// How long this viewer has held a button, if it holds one.
    pub fn held(&self) -> Option<Duration> {
        let press = self.0.lock().unwrap_or_else(|e| e.into_inner());
        press.1.map(|at| at.elapsed())
    }
}

/// What a look at the desktop found.
#[derive(Debug)]
pub enum Look {
    Files(Vec<PathBuf>),
    Nothing,
    Gap(DragGap),
}

/// Watches this desktop for drags.
pub struct Watch(Inner);

enum Inner {
    #[cfg(target_os = "linux")]
    X11(X11Watch),
    #[cfg(target_os = "linux")]
    Wayland,
    #[cfg(windows)]
    Catch(crate::windows::drag::Catcher),
    #[cfg(target_os = "macos")]
    Mac(crate::macos::drag::PasteWatch),
    /// Through a helper in the person's session.
    Service(Mutex<service_side::DragHelper>),
    /// It could not be started: said as nothing to see.
    #[cfg(any(target_os = "linux", windows))]
    None,
}

impl Watch {
    /// Starts watching: in the person's session, through a helper, when
    /// this is a system service.
    pub fn start(screen: &Screen) -> Self {
        if service_side::in_service() {
            return Self(Inner::Service(Mutex::new(service_side::DragHelper::new())));
        }
        Self::here(screen)
    }

    /// Watches the desktop this process is on.
    pub fn here(screen: &Screen) -> Self {
        #[cfg(target_os = "linux")]
        let inner = if screen.backend() == crate::linux::Backend::Wayland {
            Inner::Wayland
        } else {
            match X11Watch::start(screen.display.as_deref()) {
                Ok(watch) => Inner::X11(watch),
                Err(e) => {
                    tracing::info!("no drags out of this screen: {e:#}");
                    Inner::None
                }
            }
        };
        #[cfg(windows)]
        let inner = {
            let _ = screen;
            match crate::windows::drag::Catcher::start() {
                Ok(catcher) => Inner::Catch(catcher),
                Err(e) => {
                    tracing::info!("no drags out of this screen: {e:#}");
                    Inner::None
                }
            }
        };
        #[cfg(target_os = "macos")]
        let inner = {
            let _ = screen;
            Inner::Mac(crate::macos::drag::PasteWatch::start())
        };
        Self(inner)
    }

    /// What is being dragged by a press held for `held`.
    pub fn look(&self, held: Duration) -> Look {
        match &self.0 {
            #[cfg(target_os = "linux")]
            Inner::X11(watch) => watch.look(held),
            #[cfg(target_os = "linux")]
            Inner::Wayland => Look::Gap(DragGap::Wayland),
            #[cfg(windows)]
            Inner::Catch(catcher) => {
                let _ = held;
                catcher.look()
            }
            #[cfg(target_os = "macos")]
            Inner::Mac(watch) => watch.look(held),
            Inner::Service(helper) => helper.lock().unwrap_or_else(|e| e.into_inner()).look(held),
            #[cfg(any(target_os = "linux", windows))]
            Inner::None => Look::Nothing,
        }
    }
}

/// A path as it travels between the service and its helper, which are the
/// same system: not necessarily UTF-8.
pub fn path_bytes(path: &Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect()
    }
}

/// The path [`path_bytes`] made.
pub fn path_from(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let wide: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect();
        PathBuf::from(std::ffi::OsString::from_wide(&wide))
    }
}

/// What the viewer is told of `paths`: what can be read of them, at most
/// [`MAX_DRAGGED`], and the paths that go with those items.
pub fn items(paths: Vec<PathBuf>) -> (Vec<DragItem>, Vec<PathBuf>) {
    let (mut items, mut kept) = (Vec::new(), Vec::new());
    for path in paths {
        if items.len() >= MAX_DRAGGED {
            tracing::info!("a drag of over {MAX_DRAGGED} items was cut there");
            break;
        }
        let (Ok(meta), Some(name)) = (std::fs::metadata(&path), path.file_name()) else {
            continue;
        };
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        items.push(DragItem {
            name: pace_ssh::names::from_os(name),
            size: if meta.is_file() { meta.len() } else { 0 },
            folder: meta.is_dir(),
        });
        kept.push(path);
    }
    (items, kept)
}

/// One file, or a folder with nothing in it, of what a fetch sends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Where it is here ([`path_bytes`]).
    pub path: Vec<u8>,
    pub name: String,
    /// The folders it is in, the outermost first.
    pub folder: Vec<String>,
    pub size: u64,
    pub empty_folder: bool,
}

/// Everything `top` holds: itself when it is a file, and when a folder the
/// files inside it. A link inside is left out, never followed.
pub fn entries(top: &Path) -> io::Result<Vec<Entry>> {
    use pace_ssh::names::from_os;
    let meta = std::fs::metadata(top)?;
    let name = top
        .file_name()
        .map(from_os)
        .ok_or_else(|| io::Error::other("it has no name"))?;
    if meta.is_file() {
        return Ok(vec![Entry {
            path: path_bytes(top),
            name,
            folder: Vec::new(),
            size: meta.len(),
            empty_folder: false,
        }]);
    }
    if !meta.is_dir() {
        return Err(io::Error::other("it is neither a file nor a folder"));
    }
    let mut out = Vec::new();
    let mut stack = vec![(top.to_path_buf(), vec![name])];
    while let Some((dir, folder)) = stack.pop() {
        if folder.len() > MAX_DEPTH {
            continue;
        }
        let mut holds = false;
        for entry in std::fs::read_dir(&dir)?.flatten() {
            if out.len() + stack.len() >= MOST_ENTRIES {
                return Err(io::Error::other(format!(
                    "it holds more than {MOST_ENTRIES} files and folders"
                )));
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                holds = true;
                let mut inner = folder.clone();
                inner.push(from_os(&entry.file_name()));
                stack.push((entry.path(), inner));
            } else if kind.is_file() {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                holds = true;
                out.push(Entry {
                    path: path_bytes(&entry.path()),
                    name: from_os(&entry.file_name()),
                    folder: folder.clone(),
                    size: meta.len(),
                    empty_folder: false,
                });
            }
        }
        if !holds {
            out.push(Entry {
                path: path_bytes(&dir),
                name: String::new(),
                folder,
                size: 0,
                empty_folder: true,
            });
        }
    }
    Ok(out)
}

/// Up to `len` bytes of the file at `path`, from `offset`.
pub fn read_at(path: &Path, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0u8; len.min(CHUNK)];
    let n = file.read(&mut bytes)?;
    bytes.truncate(n);
    Ok(bytes)
}

/// Where a fetch's bytes come from.
enum Reader {
    Here,
    Helper(service_side::DragFiles),
}

impl Reader {
    fn entries(&mut self, path: &Path) -> anyhow::Result<Vec<Entry>> {
        match self {
            Self::Here => Ok(entries(path)?),
            Self::Helper(helper) => helper.entries(path),
        }
    }

    fn read(&mut self, path: &Path, at: u64, len: usize) -> anyhow::Result<Vec<u8>> {
        match self {
            Self::Here => Ok(read_at(path, at, len)?),
            Self::Helper(helper) => helper.read(path, at, len),
        }
    }
}

/// Answers a `DragFetch` for `path` on the stream it came on.
pub async fn serve(mut send: quinn::SendStream, path: PathBuf) {
    // Set while a file's bytes are on their way: a refusal could then be
    // taken for more of them, so the stream is reset instead.
    let mut in_file = false;
    let sent: anyhow::Result<()> = async {
        let (entries, mut reader) = tokio::task::spawn_blocking(move || {
            let mut reader = if service_side::in_service() {
                Reader::Helper(service_side::DragFiles::open()?)
            } else {
                Reader::Here
            };
            let entries = reader.entries(&path)?;
            anyhow::Ok((entries, reader))
        })
        .await??;
        for entry in entries {
            if entry.empty_folder {
                let folder = entry.folder;
                share::send(&mut send, &Share::Folder { folder }).await?;
                continue;
            }
            let at = path_from(&entry.path);
            let size = entry.size;
            share::send(
                &mut send,
                &Share::File {
                    name: entry.name,
                    size,
                    folder: entry.folder,
                },
            )
            .await?;
            in_file = true;
            let mut done = 0u64;
            while done < size {
                let want = usize::try_from(size - done).unwrap_or(CHUNK).min(CHUNK);
                let file = at.clone();
                let (bytes, back) = tokio::task::spawn_blocking(move || {
                    let bytes = reader.read(&file, done, want);
                    (bytes, reader)
                })
                .await?;
                reader = back;
                let bytes = bytes?;
                anyhow::ensure!(!bytes.is_empty(), "the file got shorter while it was sent");
                send.write_all(&bytes).await?;
                done += bytes.len() as u64;
            }
            in_file = false;
        }
        Ok(())
    }
    .await;
    match sent {
        Ok(()) => {}
        Err(e) if in_file => {
            tracing::info!("stopped sending a dragged file: {e:#}");
            let _ = send.reset(1u32.into());
            return;
        }
        Err(e) => {
            tracing::info!("did not send a dragged file: {e:#}");
            let reason = format!("{e:#}");
            let _ = share::send(&mut send, &Share::FileRefused { reason }).await;
        }
    }
    let _ = send.finish();
    let _ = tokio::time::timeout(Duration::from_secs(5), send.stopped()).await;
}

/// The drag job of a service's helper: looks on the person's desktop when
/// the service asks.
pub fn helper_job(
    input: &mut impl Read,
    out: &mut impl io::Write,
    screen: &Screen,
) -> anyhow::Result<()> {
    use crate::windows::wire::{self, Reply, Request};
    let watch = Watch::here(screen);
    let mut payload = Vec::new();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::DragLook { held_ms } => {
                let reply = match watch.look(Duration::from_millis(held_ms)) {
                    Look::Files(paths) => Reply::Dragged {
                        paths: paths.iter().map(|p| path_bytes(p)).collect(),
                        gap: None,
                    },
                    Look::Nothing => Reply::Dragged {
                        paths: Vec::new(),
                        gap: None,
                    },
                    Look::Gap(gap) => Reply::Dragged {
                        paths: Vec::new(),
                        gap: Some(gap),
                    },
                };
                wire::send(out, &reply, &[])?;
                out.flush()?;
            }
            other => anyhow::bail!("the drag job was asked for {other:?}"),
        }
    }
}

/// A request of the files job about a drag, answered here: with the reply
/// and its payload, or `None` when it is about something else.
pub fn answer(
    request: &crate::windows::wire::Request,
) -> Option<(crate::windows::wire::Reply, Vec<u8>)> {
    use crate::windows::wire::{Reply, Request};
    let failed = |e: io::Error| Reply::Failed {
        message: format!("cannot read it: {e}"),
        ours: false,
    };
    match request {
        Request::DragList { path } => Some(match entries(&path_from(path)) {
            Ok(entries) => (Reply::DragListed(entries), Vec::new()),
            Err(e) => (failed(e), Vec::new()),
        }),
        Request::DragRead { path, offset, len } => {
            Some(match read_at(&path_from(path), *offset, *len as usize) {
                Ok(bytes) => (Reply::DragBytes, bytes),
                Err(e) => (failed(e), Vec::new()),
            })
        }
        _ => None,
    }
}

// ---------------------------------------------------------------- X11

/// Watches `XdndSelection`, and asks its owner what it holds.
#[cfg(target_os = "linux")]
struct X11Watch {
    display: Option<String>,
    /// When a program last took the selection, which is how a drag starts.
    taken: std::sync::Arc<Mutex<Option<Instant>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(target_os = "linux")]
impl Drop for X11Watch {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(target_os = "linux")]
impl X11Watch {
    fn start(display: Option<&str>) -> anyhow::Result<Self> {
        use std::os::fd::AsRawFd;
        use x11rb::{
            connection::Connection,
            protocol::{
                Event,
                xfixes::{ConnectionExt as _, SelectionEventMask},
                xproto::{ConnectionExt as _, CreateWindowAux, WindowClass},
            },
            rust_connection::RustConnection,
        };
        let (conn, screen) = RustConnection::connect(display)?;
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id()?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?
        .check()?;
        conn.xfixes_query_version(5, 0)?.reply()?;
        let selection = conn.intern_atom(false, b"XdndSelection")?.reply()?.atom;
        conn.xfixes_select_selection_input(
            window,
            selection,
            SelectionEventMask::SET_SELECTION_OWNER,
        )?
        .check()?;
        conn.flush()?;
        let taken: std::sync::Arc<Mutex<Option<Instant>>> = Default::default();
        let stop: std::sync::Arc<std::sync::atomic::AtomicBool> = Default::default();
        {
            let (taken, stop) = (taken.clone(), stop.clone());
            std::thread::Builder::new()
                .name("drag-watch".into())
                .spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        while let Ok(Some(event)) = conn.poll_for_event() {
                            if let Event::XfixesSelectionNotify(e) = event
                                && e.selection == selection
                                && e.owner != x11rb::NONE
                            {
                                *taken.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some(Instant::now());
                            }
                        }
                        let mut fd = libc::pollfd {
                            fd: conn.stream().as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        };
                        // SAFETY: one valid pollfd for the live connection.
                        unsafe { libc::poll(&mut fd, 1, 100) };
                    }
                })?;
        }
        Ok(Self {
            display: display.map(str::to_owned),
            taken,
            stop,
        })
    }

    fn look(&self, held: Duration) -> Look {
        // Taken before this press: left over from an earlier drag.
        let taken = *self.taken.lock().unwrap_or_else(|e| e.into_inner());
        if !taken.is_some_and(|at| at.elapsed() <= held) {
            tracing::debug!(
                "no drag began during this press of {} ms (selection taken {:?} ago)",
                held.as_millis(),
                taken.map(|at| at.elapsed())
            );
            return Look::Nothing;
        }
        match self.uri_list() {
            Ok(list) => {
                let paths = file_paths(&list);
                if paths.is_empty() {
                    Look::Nothing
                } else {
                    Look::Files(paths)
                }
            }
            Err(e) => {
                tracing::debug!("could not ask what is being dragged: {e:#}");
                Look::Nothing
            }
        }
    }

    /// Asks the program dragging for its list of files, the way a drop
    /// target does: toolkits answer only with the timestamp of a position
    /// they sent to the window under the pointer. So a window of a few
    /// pixels goes there for a moment, says it takes drops, turns this one
    /// down, and goes away.
    fn uri_list(&self) -> anyhow::Result<Vec<u8>> {
        use std::os::fd::AsRawFd;
        use x11rb::{
            COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE,
            connection::Connection,
            protocol::{
                Event,
                xproto::{
                    AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _,
                    CreateWindowAux, EventMask, MOTION_NOTIFY_EVENT, PropMode, StackMode,
                    WindowClass,
                },
                xtest::ConnectionExt as _,
            },
            rust_connection::RustConnection,
            wrapper::ConnectionExt as _,
        };
        const SIDE: u16 = 9;
        let (conn, screen) = RustConnection::connect(self.display.as_deref())?;
        let (root, width) = {
            let s = &conn.setup().roots[screen];
            (s.root, s.width_in_pixels)
        };
        let atom = |name: &[u8]| -> anyhow::Result<u32> {
            Ok(conn.intern_atom(false, name)?.reply()?.atom)
        };
        let (aware, position, status, selection, uris, landing) = (
            atom(b"XdndAware")?,
            atom(b"XdndPosition")?,
            atom(b"XdndStatus")?,
            atom(b"XdndSelection")?,
            atom(b"text/uri-list")?,
            atom(b"PACE_REMOTE_DRAG")?,
        );
        let pointer = conn.query_pointer(root)?.reply()?;
        let window = conn.generate_id()?;
        conn.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root,
            pointer.root_x - SIDE as i16 / 2,
            pointer.root_y - SIDE as i16 / 2,
            SIDE,
            SIDE,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            // No background: it shows what is behind it.
            &CreateWindowAux::new()
                .background_pixmap(NONE)
                .override_redirect(1),
        )?
        .check()?;
        conn.change_property32(PropMode::REPLACE, window, aware, AtomEnum::ATOM, &[5])?;
        conn.map_window(window)?;
        conn.configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
        )?;
        conn.flush()?;
        // A drag looks at what is under the pointer when the pointer moves.
        let step: i16 = if pointer.root_x as u16 > width / 2 {
            -1
        } else {
            1
        };
        let mut away = false;
        let mut nudged = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let mut asked = false;
        let mut refused = false;
        let deadline = Instant::now() + Duration::from_millis(900);
        let list = loop {
            if nudged.elapsed() >= Duration::from_millis(40) {
                nudged = Instant::now();
                let dx = if away { -step } else { step };
                away = !away;
                conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 1, 0, NONE, dx, 0, 0)?;
                conn.flush()?;
            }
            while let Some(event) = conn.poll_for_event()? {
                match event {
                    Event::ClientMessage(m) if m.type_ == position => {
                        let data = m.data.as_data32();
                        // Not taken here, whatever it is.
                        let no = ClientMessageEvent::new(32, data[0], status, [window, 0, 0, 0, 0]);
                        conn.send_event(false, data[0], EventMask::NO_EVENT, no)?;
                        if !asked {
                            asked = true;
                            conn.convert_selection(window, selection, uris, landing, data[3])?;
                        }
                        conn.flush()?;
                    }
                    Event::SelectionNotify(n) if n.requestor == window => {
                        if n.property == NONE {
                            refused = true;
                            continue;
                        }
                        let reply = conn
                            .get_property(true, window, landing, AtomEnum::ANY, 0, 1 << 18)?
                            .reply()?;
                        if away {
                            conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 1, 0, NONE, -step, 0, 0)?;
                        }
                        conn.destroy_window(window)?;
                        conn.flush()?;
                        return Ok(reply.value);
                    }
                    _ => {}
                }
            }
            if refused || Instant::now() >= deadline {
                break Vec::new();
            }
            let mut fd = libc::pollfd {
                fd: conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd for the live connection.
            unsafe { libc::poll(&mut fd, 1, 10) };
        };
        if away {
            conn.xtest_fake_input(MOTION_NOTIFY_EVENT, 1, 0, NONE, -step, 0, 0)?;
        }
        conn.destroy_window(window)?;
        conn.flush()?;
        Ok(list)
    }
}

/// The local files a `text/uri-list` names. A URI of anything else, or of
/// another machine, is left out.
#[cfg(target_os = "linux")]
pub fn file_paths(list: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let here = hostname();
    list.split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter(|line| !line.is_empty() && line[0] != b'#')
        .filter_map(|line| {
            let rest = line.strip_prefix(b"file://")?;
            let slash = rest.iter().position(|&b| b == b'/')?;
            let host = &rest[..slash];
            if !(host.is_empty() || host == b"localhost" || host == here.as_slice()) {
                return None;
            }
            let path = percent_decoded(&rest[slash..])?;
            Some(PathBuf::from(std::ffi::OsStr::from_bytes(&path)))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn percent_decoded(text: &[u8]) -> Option<Vec<u8>> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == b'%' {
            out.push(hex(*text.get(i + 1)?)? << 4 | hex(*text.get(i + 2)?)?);
            i += 3;
        } else {
            out.push(text[i]);
            i += 1;
        }
    }
    (!out.contains(&0)).then_some(out)
}

#[cfg(target_os = "linux")]
fn hostname() -> Vec<u8> {
    let mut name = [0u8; 256];
    // SAFETY: the buffer is writable for its whole length.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return Vec::new();
    }
    let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
    name[..end].to_vec()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// What a program on the desktop claims is being dragged decides which
    /// files a viewer can fetch: only local files, and each exactly as named.
    #[test]
    fn a_uri_list_gives_only_local_files() {
        let host = String::from_utf8(hostname()).unwrap();
        let list = format!(
            "# a comment\r\nfile:///home/me/a%20b.txt\r\nfile://localhost/etc/x\r\n\
             file://{host}/tmp/y\r\nfile://elsewhere/secret\r\nhttps://example.com/z\r\n\
             file:///bad%00name\r\nfile:///caf%C3%A9"
        );
        let paths = file_paths(list.as_bytes());
        assert_eq!(
            paths,
            ["/home/me/a b.txt", "/etc/x", "/tmp/y", "/café"]
                .map(PathBuf::from)
                .to_vec()
        );
    }

    /// A press decides what may be offered: nothing once it ended.
    #[test]
    fn a_press_is_held_until_its_last_button_is_up() {
        let press = Press::default();
        assert!(press.held().is_none());
        press.button(1, true);
        press.button(3, true);
        press.button(1, false);
        assert!(press.held().is_some());
        press.button(3, false);
        assert!(press.held().is_none());
        press.button(3, false);
        assert!(press.held().is_none());
    }
}
