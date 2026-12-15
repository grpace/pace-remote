//! Focus hints on Linux, from AT-SPI, the desktop's accessibility bus:
//! the same events a screen reader hears, on X11 and on Wayland.
//!
//! GTK applications speak on it by themselves. Qt and Chromium speak only
//! while the desktop's accessibility switch (`org.a11y.Status.IsEnabled`)
//! is on, so a session that wants hints turns it on and puts it back when
//! the last such session ends. On Wayland an application cannot say where
//! it is on the screen, so hints there carry no position.

use crate::{
    focus::Focused,
    platform::{FocusWatcher, Screen},
};
use anyhow::{Context, bail};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use x11rb::{
    connection::Connection as _,
    protocol::xproto::{AtomEnum, ConnectionExt as _},
};
use zbus::{
    MatchRule,
    blocking::{Connection, MessageIterator, Proxy, connection::Builder},
    message::Type,
    names::BusName,
    zvariant::{ObjectPath, OwnedObjectPath, Structure, Value},
};

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const COMPONENT: &str = "org.a11y.atspi.Component";
const TEXT: &str = "org.a11y.atspi.Text";

/// AT-SPI's roles and states this reads (`AtspiRole`, `AtspiStateType`).
const ROLE_PASSWORD: u32 = 40;
const ROLE_TERMINAL: u32 = 60;
const STATE_EDITABLE: u32 = 7;
const STATE_FOCUSED: u32 = 12;
const STATE_READ_ONLY: u32 = 43;
/// `ATSPI_COORD_TYPE_SCREEN`.
const SCREEN: u32 = 0;

/// How long one application gets to answer: one that hangs costs a hint.
const ASK_LIMIT: Duration = Duration::from_millis(400);

/// Sessions holding the desktop's accessibility switch on, and whether
/// one of them is what turned it on.
static SWITCH: Mutex<(u32, bool)> = Mutex::new((0, false));

/// The desktop's accessibility switch, held on for one session.
struct SwitchHold(Connection);

fn status(bus: &Connection) -> zbus::Result<Proxy<'_>> {
    zbus::blocking::proxy::Builder::new(bus)
        .destination("org.a11y.Bus")?
        .path("/org/a11y/bus")?
        .interface("org.a11y.Status")?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
}

impl SwitchHold {
    fn take(bus: Connection) -> Option<Self> {
        let mut held = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        if held.0 == 0 {
            let proxy = status(&bus).ok()?;
            let on = proxy.get_property::<bool>("IsEnabled").ok()?;
            if !on {
                proxy.set_property("IsEnabled", true).ok()?;
            }
            held.1 = !on;
        }
        held.0 += 1;
        Some(Self(bus))
    }
}

impl Drop for SwitchHold {
    fn drop(&mut self) {
        let mut held = SWITCH.lock().unwrap_or_else(|e| e.into_inner());
        held.0 = held.0.saturating_sub(1);
        if held.0 == 0 && std::mem::take(&mut held.1) {
            let put_back = status(&self.0).and_then(|p| {
                p.set_property("IsEnabled", false)
                    .map_err(zbus::Error::from)
            });
            if let Err(e) = put_back {
                tracing::warn!("the desktop's accessibility switch stays on: {e}");
            }
        }
    }
}

/// The accessibility bus an X display names on its root window.
fn bus_of_display(display: Option<&str>) -> anyhow::Result<Option<String>> {
    let (conn, n) = x11rb::rust_connection::RustConnection::connect(display)
        .context("cannot connect to the X display")?;
    let root = conn.setup().roots[n].root;
    let atom = conn.intern_atom(true, b"AT_SPI_BUS")?.reply()?.atom;
    if atom == 0 {
        return Ok(None);
    }
    let value = conn
        .get_property(false, root, atom, AtomEnum::STRING, 0, 1024)?
        .reply()?
        .value;
    Ok((!value.is_empty()).then(|| String::from_utf8_lossy(&value).into_owned()))
}

/// Whether the session bus is this screen's: never so for a stand-in, or
/// for an X display other than the one this session runs on.
fn session_bus_is_ours(screen: &Screen, x11: bool) -> bool {
    if pace_network::standin::only() {
        return false;
    }
    !x11 || screen.display.is_none() || screen.display == std::env::var("DISPLAY").ok()
}

pub struct AtSpiFocus {
    bus: Connection,
    /// Whether applications' positions mean anything: on X11 they do.
    positions: bool,
    hold: Option<SwitchHold>,
}

impl FocusWatcher for AtSpiFocus {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        let x11 = screen.backend() == crate::linux::Backend::X11;
        // Where the display says the bus is, then where the session says:
        // a display can name a bus that has since gone away.
        let mut addresses = Vec::new();
        if x11 {
            addresses.extend(bus_of_display(screen.display.as_deref())?);
        }
        let mut hold = None;
        if session_bus_is_ours(screen, x11)
            && let Ok(session) = Connection::session()
        {
            let asked = session.call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            );
            addresses.extend(
                asked
                    .ok()
                    .and_then(|m| m.body().deserialize::<String>().ok()),
            );
            hold = SwitchHold::take(session);
        }
        if addresses.is_empty() {
            bail!("this desktop has no accessibility bus (AT-SPI)");
        }
        let bus = addresses
            .iter()
            .find_map(|address| {
                Builder::address(address.as_str())
                    .ok()?
                    .method_timeout(ASK_LIMIT)
                    .build()
                    .ok()
            })
            .context("cannot connect to the accessibility bus")?;
        Ok(Self {
            bus,
            positions: x11,
            hold,
        })
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Focused) -> bool) -> anyhow::Result<()> {
        let Self {
            bus,
            positions,
            hold: _hold,
        } = self;
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.a11y.atspi.Event.Object")?
            .build();
        let events = MessageIterator::for_match_rule(rule, &bus, Some(64))?;
        // Toolkits send only what somebody listens for.
        for event in ["object:state-changed:focused", "object:text-caret-moved"] {
            bus.call_method(
                Some("org.a11y.atspi.Registry"),
                "/org/a11y/atspi/registry",
                Some("org.a11y.atspi.Registry"),
                "RegisterEvent",
                &(event, Vec::<&str>::new(), ""),
            )
            .context("the accessibility registry would not listen")?;
        }

        // A thread for the events, so this one can look at `stop`.
        let (tx, rx) = mpsc::sync_channel(64);
        std::thread::Builder::new()
            .name("focus-events".into())
            .spawn(move || {
                for message in events {
                    let Ok(message) = message else { break };
                    if tx.send(message).is_err() {
                        break;
                    }
                }
            })?;

        let mut now: Option<(String, OwnedObjectPath)> = None;
        let mut field = 0u32;
        // AT-SPI cannot be asked where the focus is now, only told when it
        // moves: the first word of a session says nothing has it, so the
        // first real move counts as one.
        if !send(Focused {
            editable: false,
            password: false,
            field,
            rect: None,
        }) {
            return Ok(());
        }
        while !stop.load(Ordering::Relaxed) {
            let message = match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(message) => message,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let header = message.header();
            let (Some(member), Some(sender), Some(path)) =
                (header.member(), header.sender(), header.path())
            else {
                continue;
            };
            let source = (sender.to_string(), OwnedObjectPath::from(path.clone()));
            let body = message.body();
            let Ok(event) = body.deserialize::<Structure<'_>>() else {
                continue;
            };
            let focus_gained = match (member.as_str(), event.fields()) {
                ("StateChanged", [Value::Str(kind), Value::I32(on), ..])
                    if kind.as_str() == "focused" =>
                {
                    Some(*on != 0)
                }
                ("TextCaretMoved", _) => None,
                _ => continue,
            };
            let reading = match focus_gained {
                Some(true) => {
                    if now.as_ref() != Some(&source) {
                        field = field.wrapping_add(1);
                        now = Some(source);
                    }
                    let (name, object) = now.as_ref().expect("set above");
                    read(&bus, name, object, positions, field).unwrap_or(Focused {
                        editable: false,
                        password: false,
                        field,
                        rect: None,
                    })
                }
                // The element that had the focus lost it.
                Some(false) if now.as_ref() == Some(&source) => {
                    now = None;
                    field = field.wrapping_add(1);
                    Focused {
                        editable: false,
                        password: false,
                        field,
                        rect: None,
                    }
                }
                Some(false) => continue,
                // The caret moved in the field that has the focus.
                None if now.as_ref() == Some(&source) => {
                    let (name, object) = now.as_ref().expect("checked above");
                    match read(&bus, name, object, positions, field) {
                        Ok(reading) if reading.editable => reading,
                        _ => continue,
                    }
                }
                // A caret moving before any focus event: the field that
                // had the focus when this watcher started, if it says so.
                None if now.is_none() && has_focus(&bus, &source.0, &source.1) => {
                    field = field.wrapping_add(1);
                    now = Some(source);
                    let (name, object) = now.as_ref().expect("set above");
                    match read(&bus, name, object, positions, field) {
                        Ok(reading) if reading.editable => reading,
                        _ => continue,
                    }
                }
                None => continue,
            };
            if !send(reading) {
                break;
            }
        }
        // Closing the connection is what ends the events' thread.
        let _ = bus.close();
        Ok(())
    }
}

/// Whether the element says it has the keyboard's focus.
fn has_focus(bus: &Connection, app: &str, object: &OwnedObjectPath) -> bool {
    let Ok(name) = BusName::try_from(app) else {
        return false;
    };
    let path: ObjectPath<'_> = object.as_ref();
    bus.call_method(Some(&name), &path, Some(ACCESSIBLE), "GetState", &())
        .ok()
        .and_then(|reply| reply.body().deserialize::<Vec<u32>>().ok())
        .is_some_and(|state| state.first().is_some_and(|w| w & (1 << STATE_FOCUSED) != 0))
}

/// What the element is, and where its caret or its box is.
fn read(
    bus: &Connection,
    app: &str,
    object: &OwnedObjectPath,
    positions: bool,
    field: u32,
) -> anyhow::Result<Focused> {
    let name = BusName::try_from(app)?;
    let path: ObjectPath<'_> = object.as_ref();
    let call = |interface: &'static str, method: &'static str| {
        bus.call_method(Some(&name), &path, Some(interface), method, &())
    };
    let role: u32 = call(ACCESSIBLE, "GetRole")?.body().deserialize()?;
    let state: Vec<u32> = call(ACCESSIBLE, "GetState")?.body().deserialize()?;
    let has = |bit: u32| {
        state
            .get((bit / 32) as usize)
            .is_some_and(|w| w & (1 << (bit % 32)) != 0)
    };
    let editable = role == ROLE_TERMINAL || (has(STATE_EDITABLE) && !has(STATE_READ_ONLY));
    let rect = (editable && positions)
        .then(|| caret(bus, &name, &path).or_else(|| extents(bus, &name, &path)))
        .flatten();
    Ok(Focused {
        editable,
        password: role == ROLE_PASSWORD,
        field,
        rect,
    })
}

fn extents(bus: &Connection, app: &BusName<'_>, path: &ObjectPath<'_>) -> Option<[i32; 4]> {
    let reply = bus
        .call_method(Some(app), path, Some(COMPONENT), "GetExtents", &(SCREEN))
        .ok()?;
    let (x, y, w, h): (i32, i32, i32, i32) = reply.body().deserialize().ok()?;
    (w > 0 && h > 0).then_some([x, y, w, h])
}

fn caret(bus: &Connection, app: &BusName<'_>, path: &ObjectPath<'_>) -> Option<[i32; 4]> {
    let text = zbus::blocking::proxy::Builder::<Proxy<'_>>::new(bus)
        .destination(app.to_owned())
        .ok()?
        .path(path.to_owned())
        .ok()?
        .interface(TEXT)
        .ok()?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .ok()?;
    let offset: i32 = text.get_property("CaretOffset").ok()?;
    // Past the last character a toolkit may have no box: the one before.
    for at in [offset, offset - 1] {
        if at < 0 {
            continue;
        }
        if let Ok(reply) = bus.call_method(
            Some(app),
            path,
            Some(TEXT),
            "GetCharacterExtents",
            &(at, SCREEN),
        ) && let Ok((x, y, w, h)) = reply.body().deserialize::<(i32, i32, i32, i32)>()
            && h > 0
            && (x, y) != (0, 0)
        {
            return Some([x, y, w.max(1), h]);
        }
    }
    None
}
