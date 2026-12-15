//! Sharing with the host, as the window drives it: the clipboard both
//! ways, and files dropped on the window. The session carries it
//! (`pace_client`'s sharing); here SDL's clipboard and drop events become
//! offers and files to send, and what the session says becomes notices.
//!
//! Nothing is sent while the session is not connected. The window offers
//! this machine's clipboard only for what is copied during the session,
//! and only while the viewer's window has the focus: what the clipboard
//! held when the session started is never offered, and something copied in
//! another program waits until the user comes back to the window.
//!
//! The same rule holds the other way: what the host copies is put on this
//! machine's clipboard only while the viewer's window has the focus, when
//! the offer arrives and again when its content is applied
//! (`Session::set_focused`).
//!
//! This device's own switch (`--no-clipboard`, then the Session Bar's More
//! menu) can keep its clipboard to itself: then nothing is offered, what
//! the host offers is not taken, and the host is told so it offers
//! nothing.

use crate::clipboard::{LocalClipboard, Read, window_focused};
use pace_client::{FilesHeld, Moment, Session, files_outcome_lines, files_progress_lines, says};
use pace_protocol::share::Clip;
use pace_viewer::events::Event as Said;
use sdl3::event::Event;
use std::path::PathBuf;

/// A notice for the window: its lines, as the core words them.
pub type Notice = Vec<String>;

/// The window's half: turns SDL's clipboard and drop events into commands
/// for the network job, and the job's events into notices.
pub struct Sharing {
    clipboard: LocalClipboard,
    /// What the host takes, once it said: (clipboard, files).
    allowed: Option<(bool, bool)>,
    /// Whether this device shares its clipboard (`--no-clipboard`, then
    /// the Session Bar's More menu).
    shares: bool,
    /// Whether the user was told this session's host does not share its
    /// clipboard, or that this device does not, since it last changed.
    told: bool,
    /// Something was copied during this session and not yet offered: it is
    /// offered once the window has the focus.
    copied: bool,
    /// Paths of a drop in progress.
    dropping: Vec<PathBuf>,
    /// Files to send once the host says it takes them (`--send-files`).
    queued: Vec<PathBuf>,
    /// The clipboard's change count when last looked at (Windows).
    #[cfg(windows)]
    sequence: u32,
}

impl Sharing {
    pub fn new(send_files: Vec<PathBuf>, shares: bool) -> Self {
        Self {
            clipboard: LocalClipboard::default(),
            allowed: None,
            shares,
            told: false,
            copied: false,
            dropping: Vec::new(),
            queued: send_files,
            #[cfg(windows)]
            sequence: sequence(),
        }
    }

    pub fn shares(&self) -> bool {
        self.shares
    }

    /// What can hold this machine's clipboard for a large copy from the
    /// host, for the session to claim through.
    pub fn claimer(&mut self) -> Option<std::sync::Arc<dyn pace_clipboard::Claimer>> {
        self.clipboard.claimer()
    }

    /// This device's switch changed, from the Session Bar's More menu.
    /// What was copied while it was off stays here.
    pub fn set_shares(&mut self, on: bool) {
        self.shares = on;
        self.told = false;
        self.copied = false;
        if on {
            self.clipboard.session_started();
        }
    }

    /// The paste shortcut (Ctrl+V, Ctrl+Shift+V, Cmd+V) went to the host
    /// while the clipboard does not cross: says why, once.
    pub fn on_paste_key(&mut self, host: &str, live: bool) -> Option<Notice> {
        if !live || self.told {
            return None;
        }
        let notice = if !self.shares {
            Some(self.off_here())
        } else if matches!(self.allowed, Some((false, _))) {
            Some(self.off_there(host))
        } else {
            None
        };
        self.told |= notice.is_some();
        notice
    }

    fn off_here(&self) -> Notice {
        says(Moment::ClipboardOffHere {
            device: "device".into(),
            turn_on: false,
        })
    }

    fn off_there(&self, host: &str) -> Notice {
        says(Moment::ClipboardOffThere { host: host.into() })
    }

    /// The session dropped: whatever the host allowed is asked again.
    pub fn disconnected(&mut self) {
        self.allowed = None;
        self.told = false;
        self.copied = false;
    }

    /// Offers what was copied during the session, if anything was and the
    /// window has the focus now. Says what was too large to go.
    fn offer_copied(&mut self, session: &Session, host: &str) -> Option<Notice> {
        if !(self.copied && window_focused()) {
            return None;
        }
        self.copied = false;
        let clip = self.clipboard.changed()?;
        self.offer(clip, session, host)
    }

    /// Offers a copy the clipboard read, and says what was too large to go.
    fn offer(&mut self, clip: Clip, session: &Session, host: &str) -> Option<Notice> {
        let notice = clip.withheld.map(|why| {
            tracing::info!(
                "{} copied here was not sent to {host}: {}",
                why.what(),
                why.reason()
            );
            says(Moment::CopyTooLarge {
                host: host.into(),
                what: why.what().into(),
                why: why.reason(),
                phone: false,
            })
        });
        session.offer_clipboard(clip);
        notice
    }

    /// What the window's loop asks each turn: a read of the clipboard that
    /// has ended (X11), and on Windows a change SDL does not hear of until
    /// the focus leaves and comes back.
    pub fn poll(&mut self, session: &Session, host: &str, live: bool) -> Option<Notice> {
        #[cfg(windows)]
        {
            let now = sequence();
            if now != std::mem::replace(&mut self.sequence, now)
                && let Some(notice) = self.clipboard_changed(session, host, live)
            {
                return Some(notice);
            }
        }
        match self.clipboard.poll(window_focused()) {
            Read::Nothing => None,
            // Copied while the window lost the focus: read again on return.
            Read::Unfocused => {
                self.copied = true;
                None
            }
            Read::Copied(clip)
                if live && self.shares && matches!(self.allowed, Some((true, _))) =>
            {
                self.offer(clip, session, host)
            }
            Read::Copied(_) => None,
        }
    }

    /// The clipboard changed: what is done about it depends on who shares.
    fn clipboard_changed(&mut self, session: &Session, host: &str, live: bool) -> Option<Notice> {
        match self.allowed {
            // Kept here: said once, and only for a copy made in the
            // session's window.
            Some(_) if live && !self.shares => {
                if !self.told && window_focused() {
                    self.told = true;
                    Some(self.off_here())
                } else {
                    None
                }
            }
            Some((true, _)) if live => {
                self.copied = true;
                self.offer_copied(session, host)
            }
            Some((false, _)) if live && !self.told => {
                self.told = true;
                Some(self.off_there(host))
            }
            _ => None,
        }
    }

    /// Handles SDL's clipboard and drop events; `live` is whether the
    /// session is connected and answering. Returns whether the event was
    /// one of those, and a notice to show if there is one.
    pub fn on_sdl(
        &mut self,
        event: &Event,
        session: &Session,
        host: &str,
        live: bool,
    ) -> (bool, Option<Notice>) {
        match event {
            // Coming back to the window offers what was copied meanwhile.
            // Not taken: the window handles focus too.
            Event::Window {
                win_event: sdl3::event::WindowEvent::FocusGained,
                ..
            } => {
                if live && self.shares && matches!(self.allowed, Some((true, _))) {
                    return (false, self.offer_copied(session, host));
                }
                (false, None)
            }
            Event::ClipboardUpdate { .. } => (true, self.clipboard_changed(session, host, live)),
            Event::DropBegin { .. } => {
                self.dropping.clear();
                (true, None)
            }
            Event::DropFile { filename, .. } => {
                self.dropping.push(PathBuf::from(filename));
                (true, None)
            }
            Event::DropComplete { .. } => {
                let paths = std::mem::take(&mut self.dropping);
                (true, self.send_files(paths, session, host, live))
            }
            Event::DropText { .. } => (true, None),
            _ => (false, None),
        }
    }

    fn send_files(
        &mut self,
        paths: Vec<PathBuf>,
        session: &Session,
        host: &str,
        live: bool,
    ) -> Option<Notice> {
        if paths.is_empty() {
            return None;
        }
        let why = match self.allowed {
            _ if !live => FilesHeld::NotConnected,
            None => FilesHeld::NotSaid,
            Some((_, false)) => FilesHeld::Off,
            Some((_, true)) => {
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                session.send_files(paths.clone());
                return Some(says(Moment::FilesSending {
                    host: host.into(),
                    paths,
                }));
            }
        };
        Some(says(Moment::FilesHeld {
            host: host.into(),
            why,
        }))
    }

    /// Handles what the session said about sharing; anything else it said
    /// is not for here.
    pub fn on_net(&mut self, event: Said, session: &Session, host: &str) -> Option<Notice> {
        match event {
            Said::Sharing { clipboard, files } => {
                tracing::info!(
                    "the computer {} the clipboard and {} files",
                    if clipboard { "shares" } else { "doesn't share" },
                    if files { "accepts" } else { "doesn't accept" },
                );
                let before = self.allowed.replace((clipboard, files));
                // What the clipboard holds now was copied before this
                // session, or while the host did not share: it is never
                // handed to the host. A device keeping its clipboard to
                // itself does not read it at all; turning sharing on
                // takes this reading then (`set_shares`).
                if self.shares {
                    self.clipboard.session_started();
                }
                self.copied = false;
                // Again during the session: the host's setting changed.
                if let Some((was, _)) = before
                    && was != clipboard
                {
                    self.told = false;
                    if !self.shares {
                        return None;
                    }
                    return Some(says(Moment::ClipboardThere {
                        host: host.into(),
                        on: clipboard,
                    }));
                }
                let queued = std::mem::take(&mut self.queued);
                self.send_files(queued, session, host, true)
            }
            Said::NotCarried { .. } if !self.shares => None,
            // The host's copy did not come: said at once, whichever side
            // it was copied on, and the host's older copy here is cleared
            // so a paste does not give it in its place (only while the
            // window has the focus, as the host's copies are applied).
            Said::NotCarried { why, alone } => {
                tracing::info!(
                    "{} copied on {host} did not come here: {}",
                    why.what,
                    why.reason
                );
                let cleared = alone && window_focused() && self.clipboard.clear_from_host();
                Some(says(Moment::HostCopyMissed {
                    host: host.into(),
                    what: why.what,
                    why: why.reason,
                    cleared,
                    phone: false,
                }))
            }
            // Turned off here while it was fetched: not taken.
            Said::HostClipboard { .. } if !self.shares => None,
            // The focus left while it was fetched: dropped, as an offer
            // made while it was away is.
            Said::HostClipboard { .. } if !window_focused() => {
                tracing::debug!("dropped the host's clipboard: the viewer's window lost the focus");
                None
            }
            Said::HostClipboard { text, png } => {
                let mut clip = Clip {
                    text,
                    png,
                    withheld: None,
                };
                tracing::debug!(
                    "{host} copied {}",
                    clip.items()
                        .iter()
                        .map(|i| format!("{:?} of {} bytes", i.kind, i.size))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                // More than this desktop's clipboard can hold from here:
                // said, as a copy too large to carry is.
                let most = crate::clipboard::most_held();
                let over = [
                    clip.png.as_ref().map(Vec::len),
                    clip.text.as_ref().map(String::len),
                ]
                .into_iter()
                .flatten()
                .find(|&len| len > most);
                let Some(len) = over else {
                    self.clipboard.apply(clip);
                    return None;
                };
                let what = if clip.png.as_ref().is_some_and(|p| p.len() == len) {
                    clip.png = None;
                    "The image"
                } else {
                    clip.text = None;
                    "The text"
                };
                let mb = |bytes: usize| (bytes as f64 / f64::from(1u32 << 20)).round();
                tracing::info!(
                    "{what} copied on {host} is {} MB, more than this desktop's clipboard holds \
                     from Pace Remote ({} MB)",
                    mb(len),
                    mb(most)
                );
                let cleared = if clip.is_empty() {
                    self.clipboard.clear_from_host()
                } else {
                    self.clipboard.apply(clip);
                    false
                };
                Some(says(Moment::HostCopyMissed {
                    host: host.into(),
                    what: what.into(),
                    why: format!(
                        "it's {} MB, more than this desktop's clipboard takes from Pace Remote ({} \
                         MB)",
                        mb(len),
                        mb(most)
                    ),
                    cleared,
                    phone: false,
                }))
            }
            Said::PasteFailed { on_host, why } => {
                tracing::info!(
                    "a paste did not get the other side's copy (on {host}: {on_host}): {why}"
                );
                Some(says(Moment::PasteFailed {
                    host: host.into(),
                    on_host,
                    why,
                }))
            }
            Said::FilesProgress(p) => Some(files_progress_lines(p, host.into())),
            Said::FilesSent(outcome) => {
                for s in &outcome.saved {
                    tracing::info!("sent {} to {host}, saved as {}", s.name, s.saved_as);
                }
                for f in &outcome.failed {
                    tracing::warn!("{} was not sent to {host}: {}", f.name, f.reason);
                }
                Some(files_outcome_lines(outcome, host.into()))
            }
            _ => None,
        }
    }
}

/// The Windows clipboard's change count.
#[cfg(windows)]
fn sequence() -> u32 {
    // SAFETY: no arguments, and it only reads a counter.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}
