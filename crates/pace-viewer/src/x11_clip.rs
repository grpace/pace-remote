//! Reading the X11 clipboard off the window's thread. SDL reads it on the
//! main thread, in the middle of the frame loop, and a large copy takes
//! its owner a good part of a second to hand over: the stream would stop
//! for that long. Here a connection of its own asks the owner and waits,
//! so nothing the window draws waits with it.
//!
//! Only reading: what this viewer puts on the clipboard stays with SDL,
//! which serves it to programs that paste.

use pace_protocol::share::{Clip, ClipKind, MAX_CLIPBOARD, NotCarried};
use std::{
    os::fd::AsRawFd,
    time::{Duration, Instant},
};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, Property, Window,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
};

/// How long the clipboard's owner may take over each step.
const STEP: Duration = Duration::from_secs(3);

/// What this display's clipboard holds, in the kinds that travel. An error
/// means it could not be asked here, and SDL should be asked instead.
pub fn read() -> anyhow::Result<Clip> {
    let (conn, screen) = RustConnection::connect(None)?;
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
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?
    .check()?;
    let atom =
        |name: &[u8]| -> anyhow::Result<Atom> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
    let reader = Reader {
        clipboard: atom(b"CLIPBOARD")?,
        incr: atom(b"INCR")?,
        landing: atom(b"PACE_REMOTE_VIEWER_CLIPBOARD")?,
        window,
        conn: &conn,
    };
    let targets = atom(b"TARGETS")?;
    let (utf8, plain_utf8, plain, png) = (
        atom(b"UTF8_STRING")?,
        atom(b"text/plain;charset=utf-8")?,
        atom(b"text/plain")?,
        atom(b"image/png")?,
    );
    if conn.get_selection_owner(reader.clipboard)?.reply()?.owner == NONE {
        return Ok(Clip::default());
    }
    let Got::Bytes(list) = reader.convert(targets)? else {
        anyhow::bail!("the clipboard's owner didn't say what it holds");
    };
    let held: Vec<Atom> = list
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_ne_bytes(*b))
        .collect();
    let mut clip = Clip::default();
    let string = u32::from(AtomEnum::STRING);
    if let Some(&target) = [utf8, plain_utf8, plain, string]
        .iter()
        .find(|t| held.contains(t))
    {
        match reader.convert(target)? {
            Got::Bytes(bytes) if target == string => {
                clip.text = Some(bytes.iter().map(|&b| char::from(b)).collect());
            }
            Got::Bytes(bytes) => clip.text = Some(String::from_utf8_lossy(&bytes).into_owned()),
            Got::TooLarge(size) => {
                clip.withheld = Some(NotCarried::TooLarge {
                    kind: ClipKind::Text,
                    size,
                });
            }
            Got::Nothing => {}
        }
    }
    if held.contains(&png) {
        match reader.convert(png)? {
            Got::Bytes(bytes) => clip.png = Some(bytes),
            Got::TooLarge(size) => {
                clip.withheld = Some(NotCarried::TooLarge {
                    kind: ClipKind::Png,
                    size,
                });
            }
            Got::Nothing => {}
        }
    }
    Ok(clip.within_limits())
}

enum Got {
    Bytes(Vec<u8>),
    /// Over the limit: its size, or 0 when only that is known.
    TooLarge(u64),
    /// The owner refused, or stopped answering.
    Nothing,
}

struct Reader<'a> {
    conn: &'a RustConnection,
    window: Window,
    clipboard: Atom,
    incr: Atom,
    landing: Atom,
}

impl Reader<'_> {
    /// Asks the owner for `target` and takes the answer, in INCR pieces
    /// when it sends them.
    fn convert(&self, target: Atom) -> anyhow::Result<Got> {
        let (conn, window, landing) = (self.conn, self.window, self.landing);
        conn.delete_property(window, landing)?;
        conn.convert_selection(window, self.clipboard, target, landing, CURRENT_TIME)?;
        conn.flush()?;
        let Some(property) = self.wait(|e| match e {
            Event::SelectionNotify(n) if n.requestor == window => Some(n.property),
            _ => None,
        })?
        else {
            return Ok(Got::Nothing);
        };
        if property == NONE {
            return Ok(Got::Nothing);
        }
        let most = (MAX_CLIPBOARD / 4 + 1) as u32;
        let reply = conn
            .get_property(true, window, landing, AtomEnum::ANY, 0, most)?
            .reply()?;
        conn.flush()?;
        if reply.type_ != self.incr {
            if reply.bytes_after > 0 {
                let size = reply.value.len() as u64 + u64::from(reply.bytes_after);
                return Ok(Got::TooLarge(size));
            }
            return Ok(Got::Bytes(reply.value));
        }
        // An INCR property's value is a lower bound of the size.
        let at_least = reply.value.get(..4).map_or(0, |b| {
            u64::from(u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        });
        if at_least > MAX_CLIPBOARD {
            return Ok(Got::TooLarge(at_least));
        }
        let mut data = Vec::new();
        loop {
            let piece = self.wait(|e| match e {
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
                return Ok(Got::Nothing);
            }
            let reply = conn
                .get_property(true, window, landing, AtomEnum::ANY, 0, most)?
                .reply()?;
            conn.flush()?;
            if reply.value.is_empty() {
                return Ok(Got::Bytes(data));
            }
            data.extend_from_slice(&reply.value);
            if data.len() as u64 > MAX_CLIPBOARD {
                return Ok(Got::TooLarge(0));
            }
        }
    }

    /// Waits up to [`STEP`] for an event `pick` takes.
    fn wait<T>(&self, pick: impl Fn(&Event) -> Option<T>) -> anyhow::Result<Option<T>> {
        let deadline = Instant::now() + STEP;
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                if let Some(found) = pick(&event) {
                    return Ok(Some(found));
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let mut fd = libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd for the live connection's descriptor.
            unsafe { libc::poll(&mut fd, 1, left.as_millis().clamp(1, 50) as i32) };
        }
    }
}
