//! A drag source on X11: the XDND protocol, on a connection and a thread
//! of its own. The window keeps the press (its implicit grab), so the
//! pointer is followed by asking for it, and programs under it are told
//! with XDND's client messages.

use super::{Ended, FETCH_LIMIT, Fetch, finish, uri_list};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};
use x11rb::{
    COPY_DEPTH_FROM_PARENT, NONE,
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask,
            KeyButMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
            SelectionRequestEvent, Window, WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// The XDND version spoken.
const VERSION: u32 = 5;

/// How often the pointer is looked at.
const TURN: Duration = Duration::from_millis(8);

/// How long a target has to finish after the drop.
const FINISH_LIMIT: Duration = Duration::from_secs(60);

struct Atoms {
    aware: Atom,
    selection: Atom,
    enter: Atom,
    position: Atom,
    status: Atom,
    leave: Atom,
    drop: Atom,
    finished: Atom,
    copy: Atom,
    uri_list: Atom,
    targets: Atom,
}

/// Starts the drag on a thread of its own. `own` is the window it started
/// from, on which a drop means nothing.
pub fn begin(own: u32, fetch: Arc<Fetch>, tell: mpsc::Sender<Ended>) -> Result<(), String> {
    let (conn, screen) =
        RustConnection::connect(None).map_err(|e| format!("couldn't reach the display: {e}"))?;
    let root = conn.setup().roots[screen].root;
    std::thread::Builder::new()
        .name("drag-source".into())
        .spawn(move || {
            let ended = match run(&conn, root, own, &fetch) {
                Ok(delivered) => finish(&fetch, delivered),
                Err(e) => {
                    fetch.cancel();
                    Ended::Failed(format!("{e:#}"))
                }
            };
            let _ = tell.send(ended);
        })
        .map_err(|e| format!("couldn't start the drag: {e}"))?;
    Ok(())
}

fn run(conn: &RustConnection, root: Window, own: Window, fetch: &Fetch) -> anyhow::Result<bool> {
    let atom =
        |name: &[u8]| -> anyhow::Result<Atom> { Ok(conn.intern_atom(false, name)?.reply()?.atom) };
    let a = Atoms {
        aware: atom(b"XdndAware")?,
        selection: atom(b"XdndSelection")?,
        enter: atom(b"XdndEnter")?,
        position: atom(b"XdndPosition")?,
        status: atom(b"XdndStatus")?,
        leave: atom(b"XdndLeave")?,
        drop: atom(b"XdndDrop")?,
        finished: atom(b"XdndFinished")?,
        copy: atom(b"XdndActionCopy")?,
        uri_list: atom(b"text/uri-list")?,
        targets: atom(b"TARGETS")?,
    };
    let source = conn.generate_id()?;
    conn.create_window(
        COPY_DEPTH_FROM_PARENT,
        source,
        root,
        -10,
        -10,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )?
    .check()?;
    // A timestamp from the server, which XDND's messages carry.
    conn.change_property8(PropMode::REPLACE, source, a.aware, AtomEnum::STRING, b"")?;
    conn.flush()?;
    let (start, started) = loop {
        if let Event::PropertyNotify(p) = conn.wait_for_event()? {
            break (p.time, Instant::now());
        }
    };
    let time = || start.wrapping_add(started.elapsed().as_millis() as u32);
    conn.set_selection_owner(source, a.selection, start)?;
    conn.flush()?;

    let mut over: Option<Window> = None;
    let mut accepted = false;
    // XDND allows one position at a time, until the status answering it.
    let mut awaiting = false;
    let mut last_sent = None;
    let send = |to: Window, kind: Atom, data: [u32; 5]| -> anyhow::Result<()> {
        let message = ClientMessageEvent::new(32, to, kind, data);
        conn.send_event(false, to, EventMask::NO_EVENT, message)?;
        Ok(())
    };
    loop {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::ClientMessage(m) if m.type_ == a.status => {
                    let data = m.data.as_data32();
                    if Some(data[0]) == over {
                        accepted = data[1] & 1 == 1;
                        awaiting = false;
                    }
                }
                Event::SelectionRequest(e) => answer(conn, &a, fetch, e)?,
                _ => {}
            }
        }
        let pointer = conn.query_pointer(root)?.reply()?;
        // Let go: dropped where it is, or nowhere.
        if !pointer.mask.contains(KeyButMask::BUTTON1) {
            let Some(target) = over.filter(|_| accepted) else {
                if let Some(target) = over {
                    send(target, a.leave, [source, 0, 0, 0, 0])?;
                    conn.flush()?;
                }
                return Ok(false);
            };
            // The drop waits for the files, so the program never waits for
            // them inside its own timeout for a selection.
            if let Err(why) = fetch.wait(FETCH_LIMIT) {
                send(target, a.leave, [source, 0, 0, 0, 0])?;
                conn.flush()?;
                anyhow::bail!(why);
            }
            send(target, a.drop, [source, 0, time(), 0, 0])?;
            conn.flush()?;
            return finish_drop(conn, &a, fetch, target);
        }
        let under =
            target_at(conn, root, &a, pointer.root_x, pointer.root_y)?.filter(|w| *w != own);
        if under != over {
            if let Some(old) = over {
                send(old, a.leave, [source, 0, 0, 0, 0])?;
            }
            if let Some(new) = under {
                send(
                    new,
                    a.enter,
                    [source, VERSION << 24, a.uri_list, NONE, NONE],
                )?;
            }
            over = under;
            accepted = false;
            awaiting = false;
            last_sent = None;
        }
        let at = (pointer.root_x, pointer.root_y);
        if let Some(target) = over
            && !awaiting
            && last_sent != Some(at)
        {
            let place = (u32::from(at.0 as u16) << 16) | u32::from(at.1 as u16);
            send(target, a.position, [source, 0, place, time(), a.copy])?;
            awaiting = true;
            last_sent = Some(at);
        }
        conn.flush()?;
        std::thread::sleep(TURN);
    }
}

/// After the drop: serves the program until it says it has finished.
fn finish_drop(
    conn: &RustConnection,
    a: &Atoms,
    fetch: &Fetch,
    target: Window,
) -> anyhow::Result<bool> {
    let deadline = Instant::now() + FINISH_LIMIT;
    while Instant::now() < deadline {
        while let Some(event) = conn.poll_for_event()? {
            match event {
                Event::SelectionRequest(e) => answer(conn, a, fetch, e)?,
                Event::ClientMessage(m)
                    if m.type_ == a.finished && m.data.as_data32()[0] == target =>
                {
                    return Ok(true);
                }
                _ => {}
            }
        }
        std::thread::sleep(TURN);
    }
    // It never said. The files are there for it either way.
    Ok(true)
}

/// Answers a program asking what the drag holds.
fn answer(
    conn: &RustConnection,
    a: &Atoms,
    fetch: &Fetch,
    e: SelectionRequestEvent,
) -> anyhow::Result<()> {
    let property = if e.property == NONE {
        e.target
    } else {
        e.property
    };
    let answered = if e.selection != a.selection {
        false
    } else if e.target == a.targets {
        conn.change_property32(
            PropMode::REPLACE,
            e.requestor,
            property,
            AtomEnum::ATOM,
            &[a.targets, a.uri_list],
        )?;
        true
    } else if e.target == a.uri_list {
        match fetch.wait(FETCH_LIMIT) {
            Ok(paths) => {
                conn.change_property8(
                    PropMode::REPLACE,
                    e.requestor,
                    property,
                    a.uri_list,
                    uri_list(&paths).as_bytes(),
                )?;
                true
            }
            Err(_) => false,
        }
    } else {
        false
    };
    conn.send_event(
        false,
        e.requestor,
        EventMask::NO_EVENT,
        SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: e.time,
            requestor: e.requestor,
            selection: e.selection,
            target: e.target,
            property: if answered { property } else { NONE },
        },
    )?;
    conn.flush()?;
    Ok(())
}

/// The window under the point that takes drops, if any: the deepest one
/// on the way down that says it speaks XDND.
fn target_at(
    conn: &RustConnection,
    root: Window,
    a: &Atoms,
    x: i16,
    y: i16,
) -> anyhow::Result<Option<Window>> {
    let mut within = root;
    let mut found = None;
    for _ in 0..32 {
        let child = conn
            .translate_coordinates(root, within, x, y)?
            .reply()?
            .child;
        if child == NONE {
            break;
        }
        let aware = conn
            .get_property(false, child, a.aware, AtomEnum::ATOM, 0, 1)?
            .reply()?;
        if aware.type_ != NONE
            && aware
                .value32()
                .and_then(|mut v| v.next())
                .is_some_and(|version| version >= 3)
        {
            found = Some(child);
        }
        within = child;
    }
    Ok(found)
}
