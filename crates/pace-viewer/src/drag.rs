//! Files dragged out of a screen and onto this device.
//!
//! When the pointer leaves the window with a button held, the session asks
//! the computer what is being dragged there. If it is files, the drag
//! becomes one of this system's own: the computer is told to cancel its
//! drag (Escape, then the button up), and a drag source of this system's
//! kind takes over, while the files come into a folder of ours.
//!
//! Each system's source is its own module. They all follow one rule: the
//! drop is held back until the files are here, so a program that asks for
//! them is never left waiting on the network (a file manager gives up
//! after a few seconds) and no window's thread waits for anything. On
//! Wayland the compositor drops when the button is let go, so there the
//! list of files the program reads is held back instead, and kept alive
//! meanwhile (`wayland::send_when_here`).

use pace_client::{DraggedItem, Session};
#[cfg(target_os = "linux")]
use std::path::Path;
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, mpsc},
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub use wayland::WaylandDrags;

/// The longest a drop is held for its files.
pub const FETCH_LIMIT: Duration = Duration::from_secs(30 * 60);

/// Folders of earlier drags older than this are removed.
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// HID usage of the Escape key.
pub const ESCAPE: u16 = 0x29;

/// The folder dragged files land in: the system's cache, as a drop target
/// may read them for a while after the drop.
fn parent() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("pace-remote").join("dragged"))
}

/// Removes what earlier drags left, once it is old enough that nothing
/// can still be copying it.
fn clean_up() {
    let Some(parent) = parent() else { return };
    let Ok(folders) = std::fs::read_dir(&parent) else {
        return;
    };
    for folder in folders.flatten() {
        let old = folder
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > KEEP_FOR);
        if old {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

/// The files of one drag on their way here.
pub struct Fetch {
    session: Arc<Session>,
    folder: PathBuf,
    items: Vec<DraggedItem>,
    landed: Mutex<Option<Result<Vec<PathBuf>, String>>>,
    came: Condvar,
}

impl Fetch {
    /// Starts fetching every item of the drag `serial`.
    fn start(
        session: Arc<Session>,
        serial: u64,
        items: Vec<DraggedItem>,
    ) -> Result<Arc<Self>, String> {
        clean_up();
        let parent = parent().ok_or("this device has no cache folder")?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let folder = parent.join(format!("{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&folder).map_err(|e| format!("couldn't make a folder: {e}"))?;
        let fetch = Arc::new(Self {
            session,
            folder,
            items,
            landed: Mutex::new(None),
            came: Condvar::new(),
        });
        let worker = fetch.clone();
        std::thread::Builder::new()
            .name("drag-fetch".into())
            .spawn(move || {
                let result = worker.fetch_all(serial);
                *worker.landed.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                worker.came.notify_all();
            })
            .map_err(|e| format!("couldn't start fetching: {e}"))?;
        Ok(fetch)
    }

    fn fetch_all(&self, serial: u64) -> Result<Vec<PathBuf>, String> {
        let folder = self.folder.to_string_lossy().into_owned();
        let mut paths = Vec::with_capacity(self.items.len());
        for index in 0..self.items.len() {
            let fetched = self
                .session
                .drag_fetch(serial, index as u32, folder.clone());
            match (fetched.path, fetched.error) {
                (Some(path), _) => paths.push(PathBuf::from(path)),
                (None, why) => {
                    return Err(why.unwrap_or_else(|| "nothing came".to_owned()));
                }
            }
        }
        Ok(paths)
    }

    /// Waits for the files: their paths here, or why they did not come.
    pub fn wait(&self, limit: Duration) -> Result<Vec<PathBuf>, String> {
        self.landed_within(limit)
            .unwrap_or_else(|| Err("the files didn't arrive in time".to_owned()))
    }

    /// Waits up to `limit` for the files: `None` while they are still
    /// coming.
    pub fn landed_within(&self, limit: Duration) -> Option<Result<Vec<PathBuf>, String>> {
        let deadline = Instant::now() + limit;
        let mut landed = self.landed.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = landed.as_ref() {
                return Some(result.clone());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            landed = self
                .came
                .wait_timeout(landed, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Why the files did not come, once that is known.
    pub fn failure(&self) -> Option<String> {
        match &*self.landed.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(Err(why)) => Some(why.clone()),
            _ => None,
        }
    }

    /// The names the items are saved under, for a source that says them
    /// before they exist.
    #[cfg(target_os = "macos")]
    fn names(&self) -> impl Iterator<Item = &str> {
        self.items.iter().map(|item| item.file_name.as_str())
    }

    /// The drag was given up on: stops fetching and removes what came.
    pub fn cancel(&self) {
        self.session.drag_stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }

    /// What to call the drag in a notice.
    fn what(&self) -> String {
        match self.items.as_slice() {
            [one] => one.name.clone(),
            many => format!("{} items", many.len()),
        }
    }
}

/// The window a drag starts from, in its system's terms.
#[derive(Clone)]
pub enum Surface {
    /// An X11 window: its id, so a drop on itself is left alone.
    #[cfg(target_os = "linux")]
    X11 {
        /// The window's X11 id.
        window: u32,
    },
    /// A Wayland surface, through the source made for it.
    #[cfg(target_os = "linux")]
    Wayland(Arc<WaylandDrags>),
    /// A window on Windows.
    #[cfg(windows)]
    Windows {
        /// Its `HWND`.
        window: isize,
    },
    /// A view on a Mac.
    #[cfg(target_os = "macos")]
    Mac {
        /// Its `NSView`, as a pointer's number.
        view: usize,
    },
}

/// How a drag out ended, for the window to say.
pub enum Ended {
    /// The files reached the program they were dropped on.
    Delivered(String),
    /// Let go somewhere that does not take files: nothing happened.
    Canceled,
    /// It could not be done, and why.
    Failed(String),
}

/// What a window does with the session's answer.
pub enum Answer {
    /// Nothing to do.
    Nothing,
    /// Files are being dragged: cancel the host's drag and take it over.
    TakeOver {
        /// The host's number for this drag.
        serial: u64,
        /// What is being dragged.
        items: Vec<DraggedItem>,
    },
    /// Say this, once.
    Say(String),
}

/// One window's part in dragging files out.
#[derive(Default)]
pub struct DragOut {
    /// Asked during this press: asked once.
    asked: bool,
    /// Said why not during this session: said once.
    told: bool,
    /// Ends of drags, from their threads.
    ended: Option<(mpsc::Sender<Ended>, mpsc::Receiver<Ended>)>,
}

impl DragOut {
    /// The pointer moved. `held` is whether the left button is down on the
    /// host, `outside` whether the pointer has left the window.
    pub fn pointer(&mut self, session: &Session, held: bool, outside: bool) {
        if !held {
            self.asked = false;
        } else if outside && !self.asked {
            self.asked = true;
            tracing::debug!("the pointer left the window with the button held: asking");
            session.drag_ask();
        }
    }

    /// The host answered. `held` is whether the button is still down: a
    /// drag let go of meanwhile has nothing left to take over.
    pub fn answered(
        &mut self,
        host: &str,
        serial: u64,
        items: Vec<DraggedItem>,
        why_not: Option<String>,
        held: bool,
    ) -> Answer {
        tracing::debug!(
            "drag {serial}: {} items, why not {why_not:?}, button held {held}",
            items.len()
        );
        if !items.is_empty() {
            return if held {
                Answer::TakeOver { serial, items }
            } else {
                Answer::Nothing
            };
        }
        match why_not {
            Some(why) if !std::mem::replace(&mut self.told, true) => Answer::Say(format!(
                "Files can't be dragged out of {host}'s screen: {why}. Open Files on {host} to \
                 bring them here."
            )),
            _ => Answer::Nothing,
        }
    }

    /// Starts this system's drag of the items, off the window's thread.
    pub fn take_over(
        &mut self,
        surface: Surface,
        session: Arc<Session>,
        serial: u64,
        items: Vec<DraggedItem>,
    ) -> Result<(), String> {
        let fetch = Fetch::start(session, serial, items)?;
        let (tell, _) = self.ended.get_or_insert_with(mpsc::channel);
        let tell = tell.clone();
        begin(surface, fetch, tell)
    }

    /// How a drag that ended went, once for each.
    pub fn poll(&mut self) -> Option<Ended> {
        self.ended.as_ref()?.1.try_recv().ok()
    }
}

/// Starts the source for `surface`.
fn begin(surface: Surface, fetch: Arc<Fetch>, tell: mpsc::Sender<Ended>) -> Result<(), String> {
    match surface {
        #[cfg(target_os = "linux")]
        Surface::X11 { window } => x11::begin(window, fetch, tell),
        #[cfg(target_os = "linux")]
        Surface::Wayland(drags) => drags.begin(fetch, tell),
        #[cfg(windows)]
        Surface::Windows { window } => windows::begin(window, fetch, tell),
        #[cfg(target_os = "macos")]
        Surface::Mac { view } => mac::begin(view, fetch, tell),
    }
}

/// How a source ended, from whether the files got there.
fn finish(fetch: &Fetch, delivered: bool) -> Ended {
    if delivered {
        Ended::Delivered(fetch.what())
    } else {
        fetch.cancel();
        Ended::Canceled
    }
}

/// A file's path as a `file://` URI, for `text/uri-list`.
#[cfg(target_os = "linux")]
fn uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The list a drop's target is given.
#[cfg(target_os = "linux")]
fn uri_list(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| uri(p) + "\r\n").collect()
}
