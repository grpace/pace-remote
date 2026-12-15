//! A drag source on a Mac: an AppKit dragging session of file promises
//! (`shim/drag_mac.m`). A promise says what the file will be called, and
//! is written once something accepts the drop, in the place it was dropped.
//! AppKit does that on a queue of the shim's, off the window's thread.
//! The name promised is the one the file was saved under here
//! (`DraggedItem::file_name`), never the host's own words.

use super::{Ended, FETCH_LIMIT, Fetch, finish};
use pace_protocol::share::safe_file_name;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    path::{Component, Path, PathBuf},
    sync::{Arc, mpsc},
};

unsafe extern "C" {
    /// Starts the session from the key view of `window`. Returns 0 when
    /// AppKit would not.
    fn pace_drag_begin(
        window: *mut c_void,
        names: *const *const c_char,
        count: usize,
        context: *mut c_void,
        write: unsafe extern "C" fn(*mut c_void, u32, *const c_char) -> i32,
        ended: unsafe extern "C" fn(*mut c_void, i32),
    ) -> i32;
}

/// What the callbacks are given.
struct Context {
    fetch: Arc<Fetch>,
    tell: mpsc::Sender<Ended>,
}

/// Whether `to`, the place AppKit names for a promise, is a plain name in
/// a folder: absolute, with no `.` or `..` in it, and a last part that
/// [`safe_file_name`] leaves as it is. What is promised is always such a
/// name; a place that is not came from somewhere else, and is refused.
fn plain_place(to: &Path) -> bool {
    let plain = to.is_absolute()
        && to
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    let name = to.file_name().and_then(|n| n.to_str());
    plain && name.is_some_and(|n| safe_file_name(n).as_deref() == Ok(n))
}

/// Moves what was fetched to where it was dropped, copying across volumes.
/// Never replaces what is already there, and the copy is marked as from
/// another computer as the fetched file was.
fn deliver(from: &Path, to: &Path) -> std::io::Result<()> {
    if moved_new(from, to)? {
        return Ok(());
    }
    if from.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            deliver(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        let mut source = std::fs::File::open(from)?;
        let mut made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        std::io::copy(&mut source, &mut made)?;
        if let Err(e) = pace_ssh::mark::from_another_computer(to) {
            tracing::debug!("could not mark a dragged file as from another computer: {e}");
        }
        Ok(())
    }
}

/// Renames `from` to `to` unless something is at `to`. False when the
/// volume cannot (another volume, or one without exclusive renames), so
/// the caller copies; an error when something is already there.
fn moved_new(from: &Path, to: &Path) -> std::io::Result<bool> {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(a), Ok(b)) = (
        CString::new(from.as_os_str().as_bytes()),
        CString::new(to.as_os_str().as_bytes()),
    ) else {
        return Err(std::io::ErrorKind::InvalidInput.into());
    };
    // SAFETY: two NUL-terminated paths that live through the call.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
        return Ok(true);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EXDEV | libc::ENOTSUP | libc::EINVAL) => Ok(false),
        _ => Err(e),
    }
}

/// AppKit wants promise `index` written at `path`, on its queue.
unsafe extern "C" fn write(context: *mut c_void, index: u32, path: *const c_char) -> i32 {
    // SAFETY: the context lives until `ended`, which AppKit calls once
    // after the promises are written; `path` is a C string for the call.
    let (context, to) = unsafe {
        use std::os::unix::ffi::OsStrExt;
        (
            &*(context as *const Context),
            PathBuf::from(std::ffi::OsStr::from_bytes(CStr::from_ptr(path).to_bytes())),
        )
    };
    if !plain_place(&to) {
        tracing::warn!(to = %to.display(), "a dragged file's place isn't a plain name; not written");
        return 0;
    }
    let Ok(paths) = context.fetch.wait(FETCH_LIMIT) else {
        return 0;
    };
    match paths.get(index as usize) {
        Some(from) => match deliver(from, &to) {
            Ok(()) => 1,
            Err(e) => {
                tracing::warn!(to = %to.display(), "couldn't write a dragged file: {e}");
                0
            }
        },
        None => 0,
    }
}

/// The session is over.
unsafe extern "C" fn ended(context: *mut c_void, delivered: i32) {
    // SAFETY: made by `Box::into_raw` in `begin`, and the shim calls this
    // exactly once.
    let context = unsafe { Box::from_raw(context as *mut Context) };
    let said = match context.fetch.failure() {
        Some(why) => {
            context.fetch.cancel();
            Ended::Failed(why)
        }
        None => finish(&context.fetch, delivered != 0),
    };
    let _ = context.tell.send(said);
}

/// Starts the drag from the window whose `NSWindow` is `view`. On the main
/// thread, as AppKit requires, and it returns at once: AppKit runs the
/// session from the event loop the window already turns.
pub fn begin(view: usize, fetch: Arc<Fetch>, tell: mpsc::Sender<Ended>) -> Result<(), String> {
    let names: Vec<CString> = fetch
        .names()
        .map(|n| CString::new(n.replace('\0', "_")).unwrap_or_default())
        .collect();
    let pointers: Vec<*const c_char> = names.iter().map(|n| n.as_ptr()).collect();
    let context = Box::into_raw(Box::new(Context {
        fetch: fetch.clone(),
        tell,
    }));
    // SAFETY: `view` is the live window; the names outlive the call, which
    // copies them; the context stays valid until `ended`, and is taken
    // back below when the session never started.
    let started = unsafe {
        pace_drag_begin(
            view as *mut c_void,
            pointers.as_ptr(),
            pointers.len(),
            context.cast(),
            write,
            ended,
        )
    };
    if started == 0 {
        // SAFETY: AppKit did not take it, so `ended` will not run.
        drop(unsafe { Box::from_raw(context) });
        fetch.cancel();
        return Err("macOS wouldn't start the drag".to_owned());
    }
    Ok(())
}
