//! This machine's clipboard, as a host and a viewer both hold it, and the
//! way either can hold it for content that has not come yet.
//!
//! When the other side copies something large, this side *claims* the
//! clipboard: programs here see what kinds it holds, and nothing travels
//! until one of them pastes. A [`Promised`] is that claim's content. Its
//! [`Promised::get`] blocks until the bytes have come, so it is only ever
//! called from a thread that serves the clipboard, never from a window's:
//! nothing a paste waits for can stop the picture.
//!
//! Each system serves a paste its own way ([`Board`]): X11 selections
//! (`x11`), `wlr-data-control` (`wlr`), delayed rendering on Windows
//! (`windows`), and on a Mac a small process of its own (`mac`), because
//! AppKit asks for promised data only on a program's main thread, which
//! in a viewer is the window's. [`Owner`] runs a board on a thread for a
//! viewer.

use pace_protocol::share::{Clip, ClipItem, ClipKind};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

mod owner;
pub use owner::Owner;

#[cfg(target_os = "macos")]
pub mod mac;
#[cfg(windows)]
pub mod windows;
#[cfg(target_os = "linux")]
pub mod wlr;
#[cfg(target_os = "linux")]
pub mod x11;

/// Where a promise's bytes come from.
pub trait Source: Send + Sync {
    /// Fetches one kind of the content, blocking the caller, within a time
    /// limit of its own. The error is in words for the person.
    fn fetch(&self, kind: ClipKind) -> Result<Vec<u8>, String>;

    /// A paste could not be given what it asked for.
    fn failed(&self, _why: &str) {}
}

/// Content this machine's clipboard claims and does not hold yet.
pub struct Promised {
    items: Vec<ClipItem>,
    source: Box<dyn Source>,
    got: Mutex<HashMap<ClipKind, Arc<Vec<u8>>>>,
    /// The last fetch that failed, and why. A program told a format is
    /// not to be had asks for the next one at once, and each would wait
    /// out the whole time limit again.
    failed: Mutex<Option<(Instant, String)>>,
}

/// How long a failed fetch stands before a paste may try it again.
const FAILURE_STANDS: Duration = Duration::from_secs(5);

impl Promised {
    /// A claim on `items`, fetched from `source` when something pastes.
    pub fn new(items: Vec<ClipItem>, source: impl Source + 'static) -> Arc<Self> {
        Arc::new(Self {
            items,
            source: Box::new(source),
            got: Mutex::default(),
            failed: Mutex::default(),
        })
    }

    /// Whether it claims `kind`.
    pub fn has(&self, kind: ClipKind) -> bool {
        self.items.iter().any(|i| i.kind == kind)
    }

    /// The bytes of `kind`, fetched the first time something asks and kept
    /// for the next. Blocks: never call it on a window's thread.
    pub fn get(&self, kind: ClipKind) -> Result<Arc<Vec<u8>>, String> {
        let mut got = self.got.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bytes) = got.get(&kind) {
            return Ok(bytes.clone());
        }
        if let Some((at, why)) = &*self.failed.lock().unwrap_or_else(|e| e.into_inner())
            && at.elapsed() < FAILURE_STANDS
        {
            return Err(why.clone());
        }
        let started = Instant::now();
        match self.source.fetch(kind) {
            Ok(bytes) => {
                tracing::debug!(
                    "fetched {} bytes of {kind:?} for a paste in {} ms",
                    bytes.len(),
                    started.elapsed().as_millis()
                );
                let bytes = Arc::new(bytes);
                got.insert(kind, bytes.clone());
                Ok(bytes)
            }
            Err(why) => {
                tracing::info!("a paste could not be given the other side's copy: {why}");
                *self.failed.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((Instant::now(), why.clone()));
                self.source.failed(&why);
                Err(why)
            }
        }
    }

    /// All of it, for a clipboard that cannot wait for a paste.
    pub fn whole(&self) -> Result<Clip, String> {
        let mut clip = Clip::default();
        for item in &self.items {
            let bytes = self.get(item.kind)?;
            match item.kind {
                ClipKind::Text => {
                    clip.text = Some(String::from_utf8_lossy(&bytes).into_owned());
                }
                ClipKind::Png => clip.png = Some(bytes.to_vec()),
            }
        }
        Ok(clip.within_limits())
    }
}

/// One system clipboard, held by the thread that made it.
pub trait Board {
    /// Waits up to `timeout`, doing meanwhile whatever holding the
    /// clipboard needs (on X11, handing this program's content to the
    /// programs that paste it). Returns whether another program changed
    /// the clipboard; changes this program made are not reported.
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool>;
    /// What the clipboard holds now, in the kinds that travel.
    fn read(&mut self) -> anyhow::Result<Clip>;
    /// Puts content on the clipboard, held until another program takes it.
    /// When this returns, a program that pastes gets this content.
    fn set(&mut self, clip: Clip) -> anyhow::Result<()>;
    /// Claims the clipboard for content fetched when something pastes.
    /// When this returns, a program that pastes is served from `promised`.
    /// A clipboard with no way to wait for a paste fetches it all now.
    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        let clip = promised.whole().map_err(anyhow::Error::msg)?;
        self.set(clip)
    }
    /// Whether the clipboard still holds this claim.
    fn holds(&self, _promised: &Arc<Promised>) -> bool {
        false
    }
    /// Lets go of this claim if the clipboard still holds it: what it
    /// promised can no longer come.
    fn release(&mut self, _promised: &Arc<Promised>) -> anyhow::Result<()> {
        Ok(())
    }
}

/// What a session gives its claims to.
pub trait Claimer: Send + Sync {
    /// Claims this machine's clipboard. `false` when it cannot be done
    /// here: the content is then fetched at once, as it would be.
    fn claim(&self, promised: Arc<Promised>) -> bool;
    /// The session that made this claim ended: what it promised can no
    /// longer come. Nothing happens if the clipboard has moved on.
    fn release(&self, promised: &Arc<Promised>);
}
