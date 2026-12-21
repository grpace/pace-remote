//! A Wayland screencast's picture kept on the GPU (Linux). The compositor
//! hands each picture over as a DMA-BUF, GPU memory, through PipeWire; the
//! capture leaves the newest in a [`Slot`] with what changed, and an
//! encoder on the same GPU copies the changed part from it there
//! (`Nvenc`, through EGL and CUDA). The picture is not read back to system
//! memory by the compositor, copied, and uploaded again, which on a 1080p
//! game is about 1 GB/s across PCIe and a stall in the compositor each
//! frame.
//!
//! An encoder that cannot import the buffers says so once
//! ([`Slot::refuse`]), and the capture asks the compositor for pictures in
//! shared memory again, as before.

use super::Rect;
use std::{
    os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// The DRM format of four bytes a pixel, blue first, with alpha: what a
/// picture composed on the GPU for an encoder is made in.
pub const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

/// One picture in a DMA-BUF, as the capture lends it out: valid until the
/// capture takes the next one.
#[derive(Clone, Copy, Debug)]
pub struct Buffer {
    pub fd: RawFd,
    /// DRM format (`XR24`, `AR24`): four bytes a pixel, blue first.
    pub fourcc: u32,
    /// The driver's layout of the memory (a DRM format modifier).
    pub modifier: u64,
    pub offset: u32,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
    /// The stream's set of buffers: a new value means new buffers, so
    /// imports of the old ones are dropped.
    pub serial: u32,
}

/// Set once an encoder could not import a screencast's DMA-BUFs: later
/// screencasts in this process ask for shared memory from the start.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// Whether screencasts may be asked for DMA-BUFs: not after an import
/// failed, and not when `PACE_DMABUF=0` says so (the way back where the
/// GPU's picture is wrong, and for comparing the two).
pub fn allowed() -> bool {
    !REFUSED.load(Ordering::Relaxed) && std::env::var("PACE_DMABUF").map_or(true, |v| v != "0")
}

/// This process hands every picture on in system memory, and no encoder
/// here reads one on the GPU (the system service's helper, whose pictures
/// cross a pipe): its screencasts ask for shared memory from the start. A
/// DMA-BUF would be left for an encoder that never comes, and the picture
/// handed on would stay black.
pub fn shared_memory_only() {
    REFUSED.store(true, Ordering::Relaxed);
}

/// Where the capture leaves its newest picture for the encoders reading
/// it: the main one and, for slower devices, the second.
#[derive(Default)]
pub struct Slot {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    current: Option<Buffer>,
    /// Each reader's id, and what changed since it last copied (`None`:
    /// nothing).
    readers: Vec<(u64, Option<Rect>)>,
    next_id: u64,
    refused: Option<String>,
}

impl Slot {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new picture, and the part of it that changed since the last.
    pub fn publish(&self, buffer: Buffer, changed: Rect) {
        let mut s = self.state();
        let whole = s.current.is_none_or(|c| {
            (c.width, c.height, c.serial) != (buffer.width, buffer.height, buffer.serial)
        });
        let all = Rect {
            x: 0,
            y: 0,
            width: buffer.width,
            height: buffer.height,
        };
        let changed = if whole { all } else { changed };
        s.current = Some(buffer);
        for (_, due) in &mut s.readers {
            *due = Some(due.map_or(changed, |d| d.union(changed)));
        }
    }

    /// The capture lets go of its pictures (it is closing, resizing or
    /// going back to shared memory): nothing is read until the next.
    pub fn clear(&self) {
        self.state().current = None;
    }

    /// An encoder could not import the pictures: the capture goes back to
    /// shared memory, and so does every capture after it.
    pub fn refuse(&self, why: String) {
        REFUSED.store(true, Ordering::Relaxed);
        tracing::warn!(
            "the screen's pictures cannot be read on the GPU ({why}); they come through \
             system memory instead"
        );
        self.state().refused.get_or_insert(why);
    }

    /// Whether an encoder refused the pictures.
    pub fn refused(&self) -> bool {
        self.state().refused.is_some()
    }

    /// A new reader, which first copies the whole picture. `beside`: for an
    /// encoder being opened and tried on another thread than the capture's
    /// ([`Reader::attach`]).
    pub fn reader(self: &Arc<Self>, beside: bool) -> Reader {
        let mut s = self.state();
        let id = s.next_id;
        s.next_id += 1;
        let whole = s.current.map(|c| Rect {
            x: 0,
            y: 0,
            width: c.width,
            height: c.height,
        });
        s.readers.push((id, whole));
        Reader {
            slot: self.clone(),
            id,
            whole: true,
            beside: beside.then_some(None),
        }
    }
}

/// One encoder's view of the slot.
pub struct Reader {
    slot: Arc<Slot>,
    id: u64,
    /// The next copy is of the whole picture, whatever changed: the first,
    /// and the one after a failed copy.
    whole: bool,
    /// Its encoder is not on the capture's thread yet, and the capture may
    /// let go of a picture while it is copied: each is lent through a
    /// descriptor of its own, the last of which is held here.
    beside: Option<Option<OwnedFd>>,
}

/// Marks the `serial` of a buffer lent through a descriptor of its own, so
/// what was imported from it is forgotten once the capture's are read.
const LENT: u32 = 1 << 31;

impl Reader {
    /// The newest picture and what changed in it since this reader last
    /// took one, or `None` when nothing did. `size` is what its encoder
    /// takes: one opened beside another for a new size is there before the
    /// capture's first picture of that size, and the pictures until then
    /// are not its own.
    pub fn take(&mut self, size: (u32, u32)) -> Option<(Buffer, Rect)> {
        let mut s = self.slot.state();
        let mut current = s.current?;
        if self.beside.is_some() && (current.width, current.height) != size {
            return None;
        }
        if let Some(held) = &mut self.beside {
            // SAFETY: the capture has this descriptor open while the buffer
            // is the slot's newest, which the lock held here keeps it.
            let lent = unsafe { BorrowedFd::borrow_raw(current.fd) }
                .try_clone_to_owned()
                .ok()?;
            current.fd = lent.as_raw_fd();
            current.serial |= LENT;
            *held = Some(lent);
        }
        let due = s
            .readers
            .iter_mut()
            .find(|(id, _)| *id == self.id)
            .and_then(|(_, due)| due.take());
        let all = Rect {
            x: 0,
            y: 0,
            width: current.width,
            height: current.height,
        };
        if std::mem::take(&mut self.whole) {
            return Some((current, all));
        }
        due.map(|r| (current, r))
    }

    /// The last copy failed: the next is of the whole picture.
    pub fn again(&mut self) {
        self.whole = true;
    }

    /// Its encoder is the capture thread's from here on: the capture's own
    /// pictures are read, the first one whole.
    pub fn attach(&mut self) {
        if self.beside.take().is_some() {
            self.whole = true;
        }
    }

    /// Whether its encoder is still being opened on another thread: a copy
    /// that fails there says nothing of the capture's pictures.
    pub fn beside(&self) -> bool {
        self.beside.is_some()
    }

    pub fn slot(&self) -> &Arc<Slot> {
        &self.slot
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let id = self.id;
        self.slot.state().readers.retain(|(r, _)| *r != id);
    }
}
