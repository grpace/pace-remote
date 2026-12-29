//! Waking and holding a Linux computer's display ([`super`]).
//!
//! | Desktop | Woken by | Held by |
//! |---|---|---|
//! | X11 | DPMS on, the server's screen saver reset, a pointer motion of nothing, XScreenSaver's own message, the desktop's screen saver told someone is here | the screen saver extension's suspend (which holds DPMS too), and the desktop's inhibitors |
//! | KDE Plasma | its screen saver service told someone is here, and KWin's outputs lit | its screen saver service's inhibitor, which PowerDevil follows |
//! | GNOME | the monitors' power on, and a kernel mouse of the host's own moved a step and back, where this account may make one | the session manager's idle inhibitor |
//! | wlroots | the outputs lit, and a virtual pointer moved a pixel and back | a virtual pointer moved by nothing every few seconds, which every idle daemon there counts |
//! | The system service | the owner's helper, by the row above; and where no screen is lit after that (a sign-in or lock screen), a mouse of its own moved a step and back | the owner's helper; at a sign-in or lock screen the same step whenever it went dark |
//!
//! `SetActive(false)` of GNOME's screen saver lifts what an idle desktop
//! covered itself with, and a lock just the same, with no password: it is
//! never called, not even after asking whether the desktop is locked, which
//! may change in between. Mutter takes no input session meanwhile either,
//! which leaves the kernel's own way in.

use super::{RENEW, Woken, wait_until_lit};
use crate::{
    display::join,
    linux::Backend,
    platform::Screen,
    system::{self, keeper::Keeper as Root, policy::Console, remote::RemoteAwake, seat},
    wayland::{self, power::Outputs, virtual_input},
};
use std::time::Duration;
use x11rb::{
    connection::Connection as _,
    protocol::{
        dpms::{ConnectionExt as _, DPMSMode},
        screensaver::ConnectionExt as _,
        xproto::{
            AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, MOTION_NOTIFY_EVENT,
            MapState, ScreenSaver, WindowClass,
        },
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};
use zbus::{
    blocking::{Connection, Proxy, connection::Builder, fdo::DBusProxy},
    proxy::MethodFlags,
};

/// What the desktop's inhibitors say it is awake for.
const WHO: &str = "Pace Remote";
const WHY: &str = "Someone is viewing this computer's screen";

/// How long one call to the desktop may take.
const ANSWERS_IN: Duration = Duration::from_secs(2);

pub enum Display {
    /// The desktop this process is on.
    Desktop(Box<Desktop>),
    /// The system service, which has none.
    Service(Box<Service>),
    /// A stand-in's test picture has no display.
    Nothing,
}

impl Display {
    pub fn new(screen: &Screen) -> Self {
        if system::in_service() {
            Self::Service(Box::new(Service::new()))
        } else {
            Self::here(screen)
        }
    }

    pub fn here(screen: &Screen) -> Self {
        if system::console::test_screen().is_some() {
            return Self::Nothing;
        }
        Self::Desktop(Box::new(Desktop::new(screen)))
    }

    pub fn wake(&mut self, opening: bool) -> Woken {
        match self {
            Self::Desktop(desktop) => desktop.wake(),
            Self::Service(service) => service.wake(opening),
            Self::Nothing => Woken::default(),
        }
    }

    pub fn hold(&mut self) {
        match self {
            Self::Desktop(desktop) => desktop.hold(),
            Self::Service(_) | Self::Nothing => {}
        }
    }

    pub fn renew(&mut self) {
        match self {
            Self::Desktop(desktop) => desktop.renew(),
            Self::Service(service) => service.renew(),
            Self::Nothing => {}
        }
    }

    /// A sign-in or lock screen is lit again when it goes dark, which is
    /// looked for more often than a hold is renewed.
    pub fn renews_every(&self) -> Duration {
        match self {
            Self::Service(_) => Duration::from_secs(5),
            Self::Desktop(_) | Self::Nothing => RENEW,
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Desktop(desktop) => desktop.describe(),
            Self::Service(_) | Self::Nothing => "nothing to say".to_owned(),
        }
    }
}

/// The session bus, when it is this desktop's own. A stand-in on an X
/// display of its own may have the person's real bus in its environment,
/// and must not wake or hold their desktop.
fn session_bus(screen: &Screen) -> Option<Connection> {
    if pace_network::standin::only() {
        // SAFETY: no arguments; only reads this process's user.
        let theirs = format!("/run/user/{}/bus", unsafe { libc::getuid() });
        if std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .map_or(true, |address| address.contains(&theirs))
        {
            return None;
        }
    }
    if screen.backend() == Backend::X11
        && let Some(named) = &screen.display
        && std::env::var("DISPLAY").as_ref() != Ok(named)
    {
        return None;
    }
    Builder::session()
        .ok()?
        .method_timeout(ANSWERS_IN)
        .build()
        .ok()
}

/// A screen saver or session manager on the session bus: its name, its
/// object and its interface.
type Object = (&'static str, &'static str, &'static str);

/// The screen savers that take `SimulateUserActivity`, which each treats as
/// a moved mouse: a locked one asks for the password. Several desktops
/// answer more than one of these names.
const SAVERS: [Object; 4] = [
    (
        "org.freedesktop.ScreenSaver",
        "/org/freedesktop/ScreenSaver",
        "org.freedesktop.ScreenSaver",
    ),
    (
        "org.mate.ScreenSaver",
        "/org/mate/ScreenSaver",
        "org.mate.ScreenSaver",
    ),
    (
        "org.xfce.ScreenSaver",
        "/org/xfce/ScreenSaver",
        "org.xfce.ScreenSaver",
    ),
    (
        "org.cinnamon.ScreenSaver",
        "/org/cinnamon/ScreenSaver",
        "org.cinnamon.ScreenSaver",
    ),
];

const GNOME_SAVER: Object = (
    "org.gnome.ScreenSaver",
    "/org/gnome/ScreenSaver",
    "org.gnome.ScreenSaver",
);

const GNOME_MONITORS: Object = (
    "org.gnome.Mutter.DisplayConfig",
    "/org/gnome/Mutter/DisplayConfig",
    "org.gnome.Mutter.DisplayConfig",
);

/// Session managers with GNOME's `Inhibit`, whose flag 8 is "the session
/// going idle". Cinnamon answers GNOME's name.
const SESSIONS: [Object; 2] = [
    (
        "org.gnome.SessionManager",
        "/org/gnome/SessionManager",
        "org.gnome.SessionManager",
    ),
    (
        "org.mate.SessionManager",
        "/org/mate/SessionManager",
        "org.mate.SessionManager",
    ),
];
const GOING_IDLE: u32 = 8;

/// One desktop, as its own programs reach it.
pub struct Desktop {
    x11: Option<X11>,
    /// The desktop on Wayland; `None` on X11.
    wayland: Option<wayland::Desktop>,
    display: Option<String>,
    bus: Option<Bus>,
    /// The desktop's inhibitors are held: they go as `bus` closes.
    inhibited: bool,
}

/// How a desktop's display stands.
#[derive(Debug, Clone, Copy, Default)]
struct Standing {
    /// Its monitors are off.
    dark: bool,
    /// A screen saver covers it.
    saver: bool,
    /// And it is locked: ending the saver leaves a lock screen, which may
    /// be the saver itself.
    locked: bool,
}

impl Standing {
    fn asleep(self) -> bool {
        self.dark || self.saver
    }

    /// What is still to come after it was asked to wake.
    fn still(self) -> bool {
        self.dark || (self.saver && !self.locked)
    }
}

/// Whether this person's session says it is locked. The owner's helper is
/// in no session of its own, and reads the one that has the screen.
pub fn session_locked() -> bool {
    !pace_network::standin::only()
        && (join::logind_locked() || seat::console(system::my_uid()) == Console::Locked)
}

impl Desktop {
    fn new(screen: &Screen) -> Self {
        let wayland = (screen.backend() == Backend::Wayland).then(wayland::desktop);
        Self {
            x11: match wayland {
                None => X11::connect(screen.display.as_deref()),
                Some(_) => None,
            },
            wayland,
            display: screen.display.clone(),
            bus: session_bus(screen).and_then(Bus::on),
            inhibited: false,
        }
    }

    fn standing(&self) -> Standing {
        let mut now = self.x11.as_ref().map(X11::standing).unwrap_or_default();
        if self.wayland.is_some() {
            now.dark |= Outputs::read().is_some_and(|outputs| outputs.all_off());
        }
        if let Some(bus) = &self.bus {
            let of_bus = bus.standing();
            now.dark |= of_bus.dark;
            now.saver |= of_bus.saver;
            now.locked |= of_bus.locked;
        }
        if now.saver && !now.locked {
            now.locked = session_locked();
        }
        now
    }

    fn describe(&self) -> String {
        let now = self.standing();
        format!(
            "the monitors are {}, {}{}",
            if now.dark { "off" } else { "on" },
            if now.saver {
                "a screen saver is running"
            } else {
                "no screen saver is running"
            },
            if now.locked { ", and it is locked" } else { "" }
        )
    }

    fn wake(&mut self) -> Woken {
        let was = self.standing();
        if !was.asleep() {
            return Woken::default();
        }
        // Read before the display is woken, which resets it.
        let idle = match self.wayland {
            Some(desktop) => join::read_wayland(desktop).idle,
            None => join::read_x11(self.display.as_deref()).idle,
        };
        join::waking(idle);
        if let Some(x11) = &self.x11
            && let Err(e) = x11.wake()
        {
            tracing::warn!("the X server would not wake its display: {e:#}");
        }
        if let Some(bus) = &self.bus {
            bus.someone_is_here();
        }
        if self.wayland.is_some() {
            match self.wayland {
                Some(wayland::Desktop::Kde) => {}
                Some(wayland::Desktop::Gnome) => {
                    if let Err(e) = system::typing::nudge_own() {
                        tracing::info!(
                            "GNOME blanked its screen, and this account may not make a mouse to \
                             wake it with: {e:#}"
                        );
                    }
                }
                _ => virtual_input::nudge(),
            }
            if let Some(mut outputs) = Outputs::read()
                && outputs.all_off()
            {
                outputs.light();
            }
        }
        wait_until_lit(|| self.standing().still());
        Woken {
            was_asleep: true,
            idle,
        }
    }

    fn hold(&mut self) {
        if let Some(x11) = &mut self.x11 {
            x11.suspend();
        }
        if !self.inhibited
            && let Some(bus) = &self.bus
        {
            bus.inhibit();
            self.inhibited = true;
        }
    }

    fn renew(&mut self) {
        if let Some(x11) = &self.x11 {
            x11.renew();
        }
        if self.wayland == Some(wayland::Desktop::Wlroots)
            || self.wayland == Some(wayland::Desktop::Other)
        {
            virtual_input::stay();
        }
    }
}

/// The connection to an X server that wakes and holds its display. The
/// server lets go of what it holds when it closes.
struct X11 {
    conn: RustConnection,
    root: u32,
    dpms: bool,
    suspended: bool,
}

/// How XScreenSaver says it is, on the root window: nothing, or the name
/// of what it is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum XScreenSaver {
    Away,
    Watching,
    Running,
    Locked,
}

impl X11 {
    fn connect(display: Option<&str>) -> Option<Self> {
        let (conn, screen) = RustConnection::connect(display).ok()?;
        let root = conn.setup().roots[screen].root;
        // The extension answers its version before anything else, as each
        // asks for.
        let _ = conn.screensaver_query_version(1, 1).ok()?.reply();
        let dpms = conn
            .dpms_capable()
            .ok()
            .and_then(|asked| asked.reply().ok())
            .is_some_and(|said| said.capable);
        Some(Self {
            conn,
            root,
            dpms,
            suspended: false,
        })
    }

    fn atom(&self, name: &str) -> anyhow::Result<u32> {
        Ok(self.conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
    }

    fn standing(&self) -> Standing {
        let dark = self.dpms
            && self
                .conn
                .dpms_info()
                .ok()
                .and_then(|asked| asked.reply().ok())
                .is_some_and(|said| said.state && said.power_level != DPMSMode::ON);
        let server = self
            .conn
            .screensaver_query_info(self.root)
            .ok()
            .and_then(|asked| asked.reply().ok())
            // 1 is "on": a window of the server's or of a saver's covers
            // the screen. 3 is "disabled".
            .is_some_and(|said| said.state == 1);
        let own = self.xscreensaver().unwrap_or(XScreenSaver::Away);
        Standing {
            dark,
            // It says it has ended as it starts to fade back in, which takes
            // three seconds, with its window over the desktop all the while.
            saver: server
                || matches!(own, XScreenSaver::Running | XScreenSaver::Locked)
                || (own == XScreenSaver::Watching && self.covered().unwrap_or(false)),
            locked: own == XScreenSaver::Locked,
        }
    }

    /// What XScreenSaver says of itself.
    fn xscreensaver(&self) -> anyhow::Result<XScreenSaver> {
        let status = self.atom("_SCREENSAVER_STATUS")?;
        let said = self
            .conn
            .get_property(false, self.root, status, AtomEnum::INTEGER, 0, 1)?
            .reply()?;
        let Some(doing) = said.value32().and_then(|mut words| words.next()) else {
            return Ok(XScreenSaver::Away);
        };
        if doing == 0 {
            return Ok(XScreenSaver::Watching);
        }
        let name = self.conn.get_atom_name(doing)?.reply()?.name;
        Ok(if name == b"LOCK" {
            XScreenSaver::Locked
        } else {
            XScreenSaver::Running
        })
    }

    /// The first of the root window's children whose property `name` passes
    /// `is`.
    fn window_with(
        &self,
        name: u32,
        is: impl Fn(u32, &[u8]) -> bool,
    ) -> anyhow::Result<Option<u32>> {
        for window in self.conn.query_tree(self.root)?.reply()?.children {
            let said = self
                .conn
                .get_property(false, window, name, AtomEnum::ANY, 0, 32)?
                .reply();
            if said.is_ok_and(|said| said.type_ != 0 && is(window, &said.value)) {
                return Ok(Some(window));
            }
        }
        Ok(None)
    }

    /// Whether a window of XScreenSaver's covers the screen.
    fn covered(&self) -> anyhow::Result<bool> {
        let shown = |window| {
            let asked = self.conn.get_window_attributes(window).ok();
            asked
                .and_then(|asked| asked.reply().ok())
                .is_some_and(|said| {
                    said.map_state == MapState::VIEWABLE && said.class == WindowClass::INPUT_OUTPUT
                })
        };
        let class: u32 = AtomEnum::WM_CLASS.into();
        let its = self.window_with(class, |window, value| {
            value.split(|b| *b == 0).any(|word| word == b"XScreenSaver") && shown(window)
        })?;
        Ok(its.is_some())
    }

    /// Tells XScreenSaver someone is here, as `xscreensaver-command
    /// -deactivate` does: it ends a running saver, or starts its wait
    /// again. A locked one asks for the password.
    fn tell_xscreensaver(&self) -> anyhow::Result<()> {
        let message = self.atom("SCREENSAVER")?;
        let deactivate = self.atom("DEACTIVATE")?;
        let version = self.atom("_SCREENSAVER_VERSION")?;
        if let Some(window) = self.window_with(version, |_, _| true)? {
            self.conn.send_event(
                false,
                window,
                EventMask::NO_EVENT,
                ClientMessageEvent::new(32, window, message, [deactivate, 0, 0, 0, 0]),
            )?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn wake(&self) -> anyhow::Result<()> {
        if self.dpms {
            self.conn.dpms_force_level(DPMSMode::ON)?.ignore_error();
        }
        self.conn.force_screen_saver(ScreenSaver::RESET)?;
        // A motion of nothing: whatever counts idle time on this server
        // starts again, and the pointer stays where it is.
        self.conn
            .xtest_fake_input(
                MOTION_NOTIFY_EVENT,
                1, // relative
                x11rb::CURRENT_TIME,
                self.root,
                0,
                0,
                0,
            )?
            .ignore_error();
        self.conn.flush()?;
        if self.xscreensaver()? != XScreenSaver::Away {
            self.tell_xscreensaver()?;
        }
        Ok(())
    }

    /// Stops the server's screen saver and its monitors' timers for as
    /// long as this connection is open.
    fn suspend(&mut self) {
        if self.suspended {
            return;
        }
        self.suspended = true;
        if let Ok(asked) = self.conn.screensaver_suspend(1) {
            asked.ignore_error();
        }
        let _ = self.conn.flush();
    }

    /// XScreenSaver keeps its own time, which only this message starts
    /// again. One that is locked is left alone: it would ask for the
    /// password each time.
    fn renew(&self) {
        if self.xscreensaver().ok() == Some(XScreenSaver::Watching) {
            let _ = self.tell_xscreensaver();
        }
    }
}

/// The desktop's own services, those that are there. Nothing is started
/// for the asking: GNOME's screen saver started under KDE never answers.
struct Bus {
    conn: Connection,
    here: Vec<String>,
}

impl Bus {
    fn on(conn: Connection) -> Option<Self> {
        let here = DBusProxy::new(&conn)
            .ok()?
            .list_names()
            .ok()?
            .into_iter()
            .map(|name| name.to_string())
            .collect();
        Some(Self { conn, here })
    }

    fn proxy(&self, (name, path, interface): Object) -> Option<Proxy<'_>> {
        if !self.here.iter().any(|here| here == name) {
            return None;
        }
        zbus::blocking::proxy::Builder::new(&self.conn)
            .destination(name)
            .ok()?
            .path(path)
            .ok()?
            .interface(interface)
            .ok()?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()
            .ok()
    }

    fn active(&self, saver: Object) -> bool {
        self.proxy(saver)
            .and_then(|p| {
                p.call_with_flags::<_, _, bool>("GetActive", MethodFlags::NoAutoStart.into(), &())
                    .ok()
                    .flatten()
            })
            .unwrap_or(false)
    }

    fn standing(&self) -> Standing {
        let gnome_dark = self
            .proxy(GNOME_MONITORS)
            .and_then(|p| p.get_property::<i32>("PowerSaveMode").ok())
            // 0 is on, and -1 a computer whose monitors cannot sleep.
            .is_some_and(|mode| mode > 0);
        // KDE's screen saver is its lock screen, and answers the
        // freedesktop name: active there says locked, and nothing about a
        // saver. The others answer that name beside their own.
        let kde = self.here.iter().any(|name| name == "org.kde.screensaver");
        let first = if kde { SAVERS.len() } else { 0 };
        // GNOME's says it is on for a lit lock screen as well.
        let gnome = self.active(GNOME_SAVER) && !session_locked();
        Standing {
            dark: gnome_dark,
            saver: gnome || SAVERS[first..].iter().any(|s| self.active(*s)),
            locked: false,
        }
    }

    /// Tells the desktop someone is here.
    fn someone_is_here(&self) {
        for saver in SAVERS {
            if let Some(p) = self.proxy(saver) {
                let _ = p.call_with_flags::<_, _, ()>(
                    "SimulateUserActivity",
                    MethodFlags::NoAutoStart.into(),
                    &(),
                );
            }
        }
        if let Some(p) = self.proxy(GNOME_MONITORS)
            && p.get_property::<i32>("PowerSaveMode")
                .is_ok_and(|mode| mode > 0)
        {
            let _ = p.set_property("PowerSaveMode", 0i32);
        }
    }

    /// Asks the desktop not to go idle, until this connection closes.
    fn inhibit(&self) {
        let mut asked = false;
        for session in SESSIONS {
            if let Some(p) = self.proxy(session) {
                asked |= p
                    .call::<_, _, u32>("Inhibit", &(WHO, 0u32, WHY, GOING_IDLE))
                    .is_ok();
            }
        }
        // A desktop whose session manager was asked has a screen saver
        // that follows it.
        if asked {
            return;
        }
        for saver in SAVERS {
            if let Some(p) = self.proxy(saver)
                && let Err(e) = p.call::<_, _, u32>("Inhibit", &(WHO, WHY))
            {
                tracing::debug!("{} would not be held: {e}", saver.0);
            }
        }
    }
}

/// The system service's display: the console, whoever is drawing on it.
pub struct Service {
    owner: Option<u32>,
    /// The owner's helper's hold on their own desktop.
    helper: Option<RemoteAwake>,
}

impl Service {
    fn new() -> Self {
        Self {
            owner: system::service().map(|service| service.marker.owner_uid),
            helper: None,
        }
    }

    /// Asks the owner's helper, whose desktop has the screen; the hold is
    /// its connection. Nothing for a screen that is not the owner's.
    fn ask_helper(&mut self, console: Console, wake: bool) -> Option<Woken> {
        if !matches!(console, Console::Desktop | Console::Locked) {
            self.helper = None;
            return None;
        }
        if self.helper.is_none() && system::remote::helper_connected() {
            self.helper = RemoteAwake::open()
                .inspect_err(|e| tracing::debug!("the owner's helper cannot wake it: {e}"))
                .ok();
        }
        let answer = self.helper.as_mut()?.ask(wake);
        if answer.is_none() {
            self.helper = None;
        }
        answer
    }

    fn console(&self) -> Console {
        self.owner.map_or(Console::Unknown, seat::console)
    }

    fn wake(&mut self, opening: bool) -> Woken {
        let console = self.console();
        let woken = self.ask_helper(console, true).unwrap_or_default();
        // A capture that opens finds the lit screens itself, and wakes them
        // the way below where there are none
        // (`crate::system::console`).
        if opening || !light(console) {
            return woken;
        }
        Woken {
            was_asleep: true,
            ..woken
        }
    }

    fn renew(&mut self) {
        let console = self.console();
        self.ask_helper(console, false);
        // No program may ask a sign-in screen to stay lit, and a lock
        // screen goes dark whatever its session was asked.
        if console != Console::Desktop {
            light(console);
        }
    }
}

/// Where no screen of the computer is lit, moves a mouse of the service's
/// own a step and back, as a hand on the real one would. Returns whether it
/// did.
fn light(console: Console) -> bool {
    if console.for_viewer().is_err() {
        return false;
    }
    let Some(service) = system::service() else {
        return false;
    };
    let Ok(mut root) = Root::connect(&service.places) else {
        return false;
    };
    let dark = |root: &mut Root| root.screens(false).is_ok_and(|(lit, _)| lit.is_empty());
    if !dark(&mut root) {
        return false;
    }
    if let Err(e) = system::typing::nudge(&mut root) {
        tracing::debug!("the display is dark and could not be woken: {e:#}");
        return false;
    }
    wait_until_lit(|| dark(&mut root));
    true
}
