//! The X11 clipboard: the CLIPBOARD selection, watched through XFIXES and
//! read and owned with the ICCCM's conversions, INCR included both ways.
//!
//! Text travels as `UTF8_STRING` (also answered as `text/plain;charset=utf-8`,
//! `TEXT` and Latin-1 `STRING`), images as `image/png`, whose bytes pass
//! through untouched. PRIMARY (the middle-click selection) is left alone.
//!
//! A claim ([`crate::Promised`]) is served the same way, except that a
//! request for its content is answered once the content has come: the
//! fetch runs on a thread of its own, and this connection keeps answering
//! everyone else meanwhile.

use crate::{Board, Promised};
use anyhow::{Context, bail};
use pace_protocol::share::{Clip, ClipKind, MAX_CLIPBOARD};
use std::{
    collections::VecDeque,
    os::fd::AsRawFd,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        xfixes::{self, ConnectionExt as _},
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux,
            EventMask, PropMode, Property, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
            SelectionRequestEvent, Timestamp, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// How long a program that pastes may take over each step of a transfer
/// before it is given up on.
const STEP_TIMEOUT: Duration = Duration::from_secs(3);

/// Content larger than this is handed over in INCR pieces of this size.
const CHUNK: usize = 1 << 20;

struct Atoms {
    clipboard: Atom,
    targets: Atom,
    timestamp: Atom,
    multiple: Atom,
    incr: Atom,
    utf8: Atom,
    text_plain_utf8: Atom,
    text: Atom,
    png: Atom,
    /// Our property for receiving conversions.
    landing: Atom,
}

/// An INCR transfer in progress to a program that pastes.
struct Outgoing {
    requestor: Window,
    property: Atom,
    kind: Atom,
    data: Vec<u8>,
    sent: usize,
    /// Whether the zero-length piece that ends the transfer went out.
    ended: bool,
    touched: Instant,
}

/// What this program holds on the clipboard.
enum Held {
    Full(Clip),
    Claim(Arc<Promised>),
}

impl Held {
    fn has(&self, kind: ClipKind) -> bool {
        match self {
            Self::Full(clip) => clip.bytes(kind).is_some(),
            Self::Claim(promised) => promised.has(kind),
        }
    }
}

/// A program waiting for content a claim is still fetching.
struct Waiting {
    request: SelectionRequestEvent,
    property: Atom,
    done: mpsc::Receiver<Result<Arc<Vec<u8>>, String>>,
}

/// This machine's X11 clipboard, read and written through a window of
/// its own on a connection of its own.
pub struct X11Clipboard {
    conn: RustConnection,
    window: Window,
    atoms: Atoms,
    /// What this program put on the clipboard and still owns.
    owned: Option<Held>,
    /// Pastes waiting for a claim's content.
    waiting: Vec<Waiting>,
    when_owned: Timestamp,
    outgoing: Vec<Outgoing>,
    /// Events read while waiting for a particular one, handled next.
    deferred: VecDeque<Event>,
    chunk: usize,
    /// Set by `convert` when the content was over `MAX_CLIPBOARD`: its
    /// size when the owner said it, else 0.
    over_limit: Option<u64>,
}

impl X11Clipboard {
    /// Opens the clipboard of `display` (`DISPLAY` when `None`).
    pub fn connect(display: Option<&str>) -> anyhow::Result<Self> {
        let (conn, screen_num) =
            RustConnection::connect(display).context("cannot connect to the X display")?;
        let root = conn.setup().roots[screen_num].root;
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
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?
        .check()
        .context("cannot create the clipboard's window")?;
        let atom = |name: &[u8]| -> anyhow::Result<Atom> {
            Ok(conn.intern_atom(false, name)?.reply()?.atom)
        };
        let atoms = Atoms {
            clipboard: atom(b"CLIPBOARD")?,
            targets: atom(b"TARGETS")?,
            timestamp: atom(b"TIMESTAMP")?,
            multiple: atom(b"MULTIPLE")?,
            incr: atom(b"INCR")?,
            utf8: atom(b"UTF8_STRING")?,
            text_plain_utf8: atom(b"text/plain;charset=utf-8")?,
            text: atom(b"TEXT")?,
            png: atom(b"image/png")?,
            landing: atom(b"PACE_REMOTE_CLIPBOARD")?,
        };
        conn.xfixes_query_version(5, 0)?
            .reply()
            .context("the X server has no XFIXES extension")?;
        conn.xfixes_select_selection_input(
            window,
            atoms.clipboard,
            xfixes::SelectionEventMask::SET_SELECTION_OWNER
                | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
        )?
        .check()
        .context("cannot watch the clipboard")?;
        let chunk = CHUNK.min(conn.maximum_request_bytes().saturating_sub(1024).max(4096));
        conn.flush()?;
        Ok(Self {
            conn,
            window,
            atoms,
            owned: None,
            waiting: Vec::new(),
            when_owned: CURRENT_TIME,
            outgoing: Vec::new(),
            deferred: VecDeque::new(),
            chunk,
            over_limit: None,
        })
    }

    /// Takes the selection for what `held` says.
    fn own(&mut self, held: Held) -> anyhow::Result<()> {
        self.owned = Some(held);
        self.when_owned = CURRENT_TIME;
        self.conn
            .set_selection_owner(self.window, self.atoms.clipboard, CURRENT_TIME)?;
        let owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)?
            .reply()?
            .owner;
        if owner != self.window {
            self.owned = None;
            bail!("the X server did not make this program the clipboard's owner");
        }
        Ok(())
    }
}

impl Board for X11Clipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut changed = false;
            while let Some(event) = self.next_event()? {
                changed |= self.handle(event)?;
            }
            self.finish_waiting()?;
            self.outgoing
                .retain(|o| o.touched.elapsed() < STEP_TIMEOUT * 3);
            if changed {
                return Ok(true);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            self.poll(left);
        }
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        let owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)?
            .reply()?
            .owner;
        if owner == NONE {
            return Ok(Clip::default());
        }
        if owner == self.window {
            // A claim's content is not read to be offered back.
            return Ok(match &self.owned {
                Some(Held::Full(clip)) => clip.clone(),
                _ => Clip::default(),
            });
        }
        let Some(targets) = self.convert(self.atoms.targets)? else {
            return Ok(Clip::default());
        };
        let targets: Vec<Atom> = targets
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| u32::from_ne_bytes(*b))
            .collect();
        let mut clip = Clip::default();
        let text_target = [self.atoms.utf8, self.atoms.text_plain_utf8]
            .into_iter()
            .find(|t| targets.contains(t));
        // Content over the limit is not read whole; what is known of its
        // size is kept, to say why it was not carried.
        let too_large = |kind, size: Option<u64>| {
            size.map(|size| pace_protocol::share::NotCarried::TooLarge { kind, size })
        };
        if let Some(target) = text_target {
            self.over_limit = None;
            match self.convert(target)? {
                Some(bytes) => clip.text = String::from_utf8(bytes).ok(),
                None => clip.withheld = too_large(ClipKind::Text, self.over_limit),
            }
        }
        if targets.contains(&self.atoms.png) {
            self.over_limit = None;
            clip.png = self.convert(self.atoms.png)?;
            if clip.png.is_none() {
                clip.withheld = too_large(ClipKind::Png, self.over_limit).or(clip.withheld);
            }
        }
        Ok(clip.within_limits())
    }

    fn set(&mut self, clip: Clip) -> anyhow::Result<()> {
        self.own(Held::Full(clip))
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        self.own(Held::Claim(promised))
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        matches!(&self.owned, Some(Held::Claim(p)) if Arc::ptr_eq(p, promised))
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        if self.holds(promised) {
            self.owned = None;
            self.conn
                .set_selection_owner(NONE, self.atoms.clipboard, CURRENT_TIME)?;
            self.conn.flush()?;
        }
        Ok(())
    }
}

impl X11Clipboard {
    fn next_event(&mut self) -> anyhow::Result<Option<Event>> {
        if let Some(event) = self.deferred.pop_front() {
            return Ok(Some(event));
        }
        Ok(self.conn.poll_for_event()?)
    }

    fn poll(&self, left: Duration) {
        let mut fd = libc::pollfd {
            fd: self.conn.stream().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = left.as_millis().clamp(1, 50) as i32;
        // SAFETY: one valid pollfd; the fd belongs to the live connection.
        unsafe { libc::poll(&mut fd, 1, ms) };
    }

    /// Handles one event. Returns whether another program took the
    /// clipboard.
    fn handle(&mut self, event: Event) -> anyhow::Result<bool> {
        match event {
            Event::XfixesSelectionNotify(e) if e.selection == self.atoms.clipboard => {
                if e.owner != self.window {
                    // Whatever this program held is gone with the ownership.
                    self.owned = None;
                    return Ok(e.owner != NONE);
                }
            }
            Event::SelectionRequest(e) => self.answer(e)?,
            Event::SelectionClear(e) if e.selection == self.atoms.clipboard => self.owned = None,
            Event::PropertyNotify(e) if e.state == Property::DELETE => {
                self.continue_incr(e.window, e.atom)?;
            }
            _ => {}
        }
        Ok(false)
    }

    /// Answers a program that pastes what this program owns. A claim's
    /// content is answered later, once it has come (`finish_waiting`).
    fn answer(&mut self, e: SelectionRequestEvent) -> anyhow::Result<()> {
        // Obsolete clients name no property: use the target's name.
        let property = if e.property == NONE {
            e.target
        } else {
            e.property
        };
        let a = &self.atoms;
        let owned = self
            .owned
            .as_ref()
            .filter(|_| e.selection == a.clipboard && e.owner == self.window);
        let answered = match owned {
            None => false,
            Some(held) if e.target == a.targets => {
                let mut targets = vec![a.targets, a.timestamp];
                if held.has(ClipKind::Text) {
                    targets.extend([a.utf8, a.text_plain_utf8, a.text, AtomEnum::STRING.into()]);
                }
                if held.has(ClipKind::Png) {
                    targets.push(a.png);
                }
                self.conn.change_property32(
                    PropMode::REPLACE,
                    e.requestor,
                    property,
                    AtomEnum::ATOM,
                    &targets,
                )?;
                true
            }
            Some(_) if e.target == a.timestamp => {
                self.conn.change_property32(
                    PropMode::REPLACE,
                    e.requestor,
                    property,
                    AtomEnum::INTEGER,
                    &[self.when_owned],
                )?;
                true
            }
            Some(_) if e.target == a.multiple => false,
            Some(Held::Claim(promised)) => {
                let Some(kind) = self.kind_of(e.target).filter(|k| promised.has(*k)) else {
                    return self.notify(&e, NONE);
                };
                let promised = promised.clone();
                let (tx, done) = mpsc::channel();
                let spawned = std::thread::Builder::new()
                    .name("clipboard-fetch".into())
                    .spawn(move || {
                        let _ = tx.send(promised.get(kind));
                    });
                if spawned.is_err() {
                    return self.notify(&e, NONE);
                }
                self.waiting.push(Waiting {
                    request: e,
                    property,
                    done,
                });
                return Ok(());
            }
            Some(Held::Full(clip)) => {
                let data = self.kind_of(e.target).and_then(|kind| {
                    clip.bytes(kind)
                        .map(|bytes| self.as_target(e.target, bytes))
                });
                match data {
                    None => false,
                    Some((kind, data)) => {
                        self.hand_over(e.requestor, property, kind, data)?;
                        true
                    }
                }
            }
        };
        self.notify(&e, if answered { property } else { NONE })
    }

    /// Which kind of content a selection target asks for.
    fn kind_of(&self, target: Atom) -> Option<ClipKind> {
        let a = &self.atoms;
        if [a.utf8, a.text_plain_utf8, a.text, AtomEnum::STRING.into()].contains(&target) {
            Some(ClipKind::Text)
        } else if target == a.png {
            Some(ClipKind::Png)
        } else {
            None
        }
    }

    /// The type and bytes `target` is answered with: Latin-1 for `STRING`,
    /// UTF-8 for the other text targets, a PNG as it is.
    fn as_target(&self, target: Atom, bytes: &[u8]) -> (Atom, Vec<u8>) {
        let a = &self.atoms;
        if target == u32::from(AtomEnum::STRING) {
            let latin1 = String::from_utf8_lossy(bytes)
                .chars()
                .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
                .collect();
            (AtomEnum::STRING.into(), latin1)
        } else if target == a.png {
            (a.png, bytes.to_vec())
        } else {
            (a.utf8, bytes.to_vec())
        }
    }

    /// Tells a program its request was answered in `property`, or refused
    /// (`NONE`).
    fn notify(&self, e: &SelectionRequestEvent, property: Atom) -> anyhow::Result<()> {
        let notify = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property,
        };
        self.conn
            .send_event(false, e.requestor, EventMask::NO_EVENT, notify)?;
        self.conn.flush()?;
        Ok(())
    }

    /// Answers the pastes whose content has come, or could not.
    fn finish_waiting(&mut self) -> anyhow::Result<()> {
        let mut i = 0;
        while i < self.waiting.len() {
            let result = match self.waiting[i].done.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => {
                    i += 1;
                    continue;
                }
                Err(mpsc::TryRecvError::Disconnected) => Err("the fetch stopped".to_owned()),
            };
            let Waiting {
                request, property, ..
            } = self.waiting.swap_remove(i);
            match result {
                Ok(bytes) => {
                    let (kind, data) = self.as_target(request.target, &bytes);
                    self.hand_over(request.requestor, property, kind, data)?;
                    self.notify(&request, property)?;
                }
                Err(_) => self.notify(&request, NONE)?,
            }
        }
        Ok(())
    }

    /// Puts `data` in the requestor's property, in INCR pieces when large.
    fn hand_over(
        &mut self,
        requestor: Window,
        property: Atom,
        kind: Atom,
        data: Vec<u8>,
    ) -> anyhow::Result<()> {
        if data.len() <= self.chunk {
            self.conn
                .change_property8(PropMode::REPLACE, requestor, property, kind, &data)?;
            return Ok(());
        }
        // The requestor deletes the property to ask for each next piece;
        // hearing that needs its property changes.
        self.conn.change_window_attributes(
            requestor,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        self.conn.change_property32(
            PropMode::REPLACE,
            requestor,
            property,
            self.atoms.incr,
            &[size],
        )?;
        self.outgoing
            .retain(|o| !(o.requestor == requestor && o.property == property));
        self.outgoing.push(Outgoing {
            requestor,
            property,
            kind,
            data,
            sent: 0,
            ended: false,
            touched: Instant::now(),
        });
        Ok(())
    }

    /// The requestor took a piece of an INCR transfer: send the next.
    fn continue_incr(&mut self, window: Window, property: Atom) -> anyhow::Result<()> {
        let Some(i) = self
            .outgoing
            .iter()
            .position(|o| o.requestor == window && o.property == property)
        else {
            return Ok(());
        };
        let o = &mut self.outgoing[i];
        if o.ended {
            self.outgoing.swap_remove(i);
            return Ok(());
        }
        let end = (o.sent + self.chunk).min(o.data.len());
        self.conn.change_property8(
            PropMode::REPLACE,
            o.requestor,
            o.property,
            o.kind,
            &o.data[o.sent..end],
        )?;
        // An empty piece says the transfer is over.
        o.ended = end == o.sent;
        o.sent = end;
        o.touched = Instant::now();
        self.conn.flush()?;
        Ok(())
    }

    /// Asks the clipboard's owner for `target` and waits for the answer,
    /// in INCR pieces if it sends them. `None` when the owner refuses, is
    /// too slow, or the content is over the limit.
    fn convert(&mut self, target: Atom) -> anyhow::Result<Option<Vec<u8>>> {
        let (window, landing) = (self.window, self.atoms.landing);
        self.conn.delete_property(window, landing)?;
        self.conn
            .convert_selection(window, self.atoms.clipboard, target, landing, CURRENT_TIME)?;
        self.conn.flush()?;
        let notified = self.wait_for(|e| match e {
            Event::SelectionNotify(n) if n.requestor == window => Some(n.property),
            _ => None,
        })?;
        let Some(property) = notified else {
            return Ok(None);
        };
        if property == NONE {
            return Ok(None);
        }
        let limit = (MAX_CLIPBOARD / 4 + 1) as u32;
        let reply = self
            .conn
            .get_property(true, window, landing, AtomEnum::ANY, 0, limit)?
            .reply()?;
        if reply.type_ != self.atoms.incr {
            if reply.bytes_after > 0 {
                self.over_limit = Some(reply.value.len() as u64 + u64::from(reply.bytes_after));
                return Ok(None);
            }
            return Ok(Some(reply.value));
        }
        // An INCR property's value is a lower bound of the size.
        let at_least = reply.value.get(..4).map_or(0, |b| {
            u64::from(u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        });
        if at_least > MAX_CLIPBOARD {
            // Over the limit before a byte of it: not read at all.
            self.over_limit = Some(at_least);
            return Ok(None);
        }
        // INCR: each piece arrives as a new value of the property, which
        // is deleted to ask for the next; an empty piece ends it.
        let mut data = Vec::new();
        loop {
            let piece = self.wait_for(|e| match e {
                Event::PropertyNotify(p)
                    if p.window == window
                        && p.atom == landing
                        && p.state == Property::NEW_VALUE =>
                {
                    Some(())
                }
                _ => None,
            })?;
            if piece.is_none() {
                return Ok(None);
            }
            let reply = self
                .conn
                .get_property(true, window, landing, AtomEnum::ANY, 0, limit)?
                .reply()?;
            self.conn.flush()?;
            if reply.value.is_empty() {
                return Ok(Some(data));
            }
            data.extend_from_slice(&reply.value);
            if data.len() as u64 > MAX_CLIPBOARD {
                // Over the limit: stop asking. The owner gives up on its own.
                // How much more there was is not known.
                self.over_limit = Some(0);
                return Ok(None);
            }
        }
    }

    /// Waits up to `STEP_TIMEOUT` for an event `pick` accepts. Requests
    /// for what this program owns are still answered meanwhile; anything
    /// else is kept for later.
    fn wait_for<T>(&mut self, pick: impl Fn(&Event) -> Option<T>) -> anyhow::Result<Option<T>> {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                if let Some(found) = pick(&event) {
                    return Ok(Some(found));
                }
                match event {
                    Event::SelectionRequest(e) => self.answer(e)?,
                    other => self.deferred.push_back(other),
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.poll(left);
        }
    }
}
