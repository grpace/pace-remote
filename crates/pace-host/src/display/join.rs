//! How a screen made for a viewer joins the computer's desktop: as its
//! main screen, or as one more beside the monitors (`Join`).
//!
//! A viewer may say which, and remembers it for this computer. One that
//! has not said leaves it to `Joins::settle`, once, when the screen is
//! made: main while nobody is using the computer or the privacy screen is
//! on, and otherwise beside, so a person working at the computer never
//! has their windows moved by someone opening it. A system that cannot
//! say whether anyone is there counts as in use.
//!
//! **Telling a person from the viewer.** Every system's idle counter also
//! counts the input the host injects, and its waking the display
//! ([`waking`]), so a reading alone cannot say who
//! touched the computer last. The host notes when it last injected
//! something (`note_input`). A reading newer than that was a person. One
//! that is not says nothing, and the reading taken before the viewer's
//! first input stands in for it.

use pace_protocol::monitor::{Join, Joining, Offer};
use std::{
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long without local input before nobody counts as using the computer.
const AWAY_AFTER: Duration = Duration::from_secs(5 * 60);

/// How close a reading may be to the host's own last input and still be
/// that input.
const OURS_WITHIN: Duration = Duration::from_millis(500);

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When the host last injected input, in milliseconds after `START` plus
/// one; 0 for not since the picture opened.
static INJECTED: AtomicU64 = AtomicU64::new(0);

/// How long the computer had been idle before the viewer's first input.
static BEFORE_VIEWER: Mutex<Option<Duration>> = Mutex::new(None);

fn before_viewer() -> std::sync::MutexGuard<'static, Option<Duration>> {
    BEFORE_VIEWER.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host injected a viewer's input just now. One atomic store: this is
/// on the input path.
pub fn note_input() {
    let at = START.elapsed().as_millis() as u64 + 1;
    INJECTED.store(at, Ordering::Relaxed);
}

/// How long ago the host last injected input, if it has in this picture.
pub fn since_input() -> Option<Duration> {
    match INJECTED.load(Ordering::Relaxed) {
        0 => None,
        at => Some(
            START
                .elapsed()
                .saturating_sub(Duration::from_millis(at - 1)),
        ),
    }
}

/// A helper process that captures while another injects is told how long
/// ago that was, and what was read `before` it where this process could
/// not ([`waking`]).
pub fn told_input(ago: Option<Duration>, before: Option<Duration>) {
    if before.is_some() {
        *before_viewer() = before;
    }
    let at = ago.map_or(0, |ago| {
        START.elapsed().saturating_sub(ago).as_millis() as u64 + 1
    });
    INJECTED.store(at, Ordering::Relaxed);
}

/// The host is about to wake the display, which starts the idle counter
/// again as a person's touch would. `idle` is what it says until then: it
/// stands for what was seen before the viewer came, unless a viewer's own
/// input is what it counts from.
pub fn waking(idle: Option<Duration>) {
    let by_viewer = match (since_input(), idle) {
        (Some(since), Some(idle)) => idle + OURS_WITHIN >= since,
        (Some(_), None) => true,
        (None, _) => false,
    };
    if !by_viewer {
        *before_viewer() = idle;
    }
    note_input();
}

/// For a helper process that captures ([`told_input`]), in milliseconds:
/// how long ago the host last injected input, and how long the computer
/// had been idle before the display was woken.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn for_helper() -> (Option<u64>, Option<u64>) {
    let ms = |d: Duration| d.as_millis() as u64;
    (since_input().map(ms), before_viewer().map(ms))
}

/// The picture closed: the next one starts from a fresh reading.
pub fn picture_closed() {
    INJECTED.store(0, Ordering::Relaxed);
    *before_viewer() = None;
}

/// What the system says of the person at the computer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reading {
    /// How long since any input, the host's own included. `None` when the
    /// system does not say.
    pub idle: Option<Duration>,
    pub locked: bool,
}

/// How long without input counts as away. A stand-in machine may shorten
/// it, to try both sides of the rule without waiting.
fn away_after() -> Duration {
    if std::env::var_os("PACE_STANDIN_ONLY").is_some()
        && let Some(secs) = std::env::var("PACE_AWAY_AFTER")
            .ok()
            .and_then(|s| s.parse().ok())
    {
        return Duration::from_secs(secs);
    }
    AWAY_AFTER
}

/// Whether `reading` says nobody is using the computer.
fn nobody_here(reading: Reading) -> bool {
    if reading.locked {
        return true;
    }
    let Some(idle) = reading.idle else {
        return false;
    };
    let after = away_after();
    match since_input() {
        None => idle >= after,
        // Something happened after the host's last input: a person.
        Some(since) if idle + OURS_WITHIN < since => idle >= after,
        // The last input was the viewer's: what was seen before it counts.
        Some(_) => before_viewer().is_some_and(|was| was >= after),
    }
}

/// Whether `reading` says someone is using the computer. A system that
/// cannot say counts as in use.
pub fn someone_here(reading: Reading) -> bool {
    !nobody_here(reading)
}

/// What a capture keeps of how its made screen joins the desktop.
#[derive(Debug, Default)]
pub struct Joins {
    /// What the viewer said, if it did.
    asked: Option<Join>,
    /// That word is only what was remembered: main then gives way to a
    /// computer someone is using.
    soft: bool,
    /// A remembered main gave way, and the screen is beside the monitors.
    held: bool,
    /// It is main only because the privacy screen is on, and goes back
    /// beside the monitors when that goes off.
    for_privacy: bool,
    /// The viewer said it wants the privacy screen, which it may not be
    /// on yet when the screen is made.
    private: bool,
    /// How the made screen joins now; none while there is no made screen.
    now: Option<Join>,
    /// The last way that was tried and failed, and why.
    failed: Option<(Join, String)>,
}

impl Joins {
    /// The viewer's word, and whether it wants the privacy screen. Read
    /// before the first screen is made, while no input of the viewer's
    /// has touched the idle counter.
    pub fn told(
        &mut self,
        how: Option<Join>,
        soft: bool,
        private: bool,
        read: impl FnOnce() -> Reading,
    ) {
        if how.is_some() {
            self.asked = how;
            self.soft = soft;
            if !soft {
                self.held = false;
                self.for_privacy = false;
            }
        }
        self.private = private;
        if since_input().is_none() {
            *before_viewer() = read().idle;
        }
    }

    /// How a screen being made now joins: as asked where it can, and by
    /// the rule otherwise. `read` is called only when the rule needs it.
    pub fn settle(
        &mut self,
        private: bool,
        main: &Offer,
        beside: &Offer,
        read: impl FnOnce() -> Reading,
    ) -> Join {
        let private = private || self.private;
        self.held = false;
        self.for_privacy = self.asked.is_none() && private && main.is_yes() && beside.is_yes();
        let mut read = Some(read);
        let mut nobody = || read.take().is_some_and(|read| nobody_here(read()));
        let wanted = match self.asked {
            Some(Join::Main) if self.soft && !private && !nobody() => {
                self.held = main.is_yes() && beside.is_yes();
                Join::Beside
            }
            Some(how) => how,
            None if private || nobody() => Join::Main,
            None => Join::Beside,
        };
        match (wanted, main.is_yes(), beside.is_yes()) {
            (Join::Main, false, _) => Join::Beside,
            (Join::Beside, _, false) => Join::Main,
            _ => wanted,
        }
    }

    /// What the viewer said, if it did.
    #[cfg(target_os = "linux")]
    pub fn asked(&self) -> Option<Join> {
        self.asked
    }

    /// Why no screen is made for a viewer that asked for one beside the
    /// monitors (not only remembering it: a second screen, or the person's
    /// choice now) where beside is not a way this computer has: it is then
    /// never made the main screen, or the computer's one screen at another
    /// size, in its place. `None` when it may be made.
    #[cfg(any(target_os = "linux", windows))]
    pub fn refused(&self, beside: &Offer) -> Option<String> {
        match (self.asked, beside) {
            (Some(Join::Beside), Offer::No(why)) if !self.soft => Some(why.clone()),
            _ => None,
        }
    }

    /// The way asked for, when there is a made screen it differs from.
    pub fn change(&self) -> Option<Join> {
        self.asked
            .filter(|how| !self.held && self.now.is_some_and(|now| now != *how))
    }

    /// The privacy screen went on or off. Returns the way to join now
    /// when that undoes what it brought about.
    pub fn privacy_changed(&mut self, on: bool) -> Option<Join> {
        self.private = on;
        if on || !self.for_privacy {
            return None;
        }
        self.for_privacy = false;
        self.now
            .filter(|now| *now == Join::Main)
            .map(|_| Join::Beside)
    }

    /// What came of trying `how`.
    pub fn did(&mut self, how: Join, result: anyhow::Result<()>) {
        match result {
            Ok(()) => (self.now, self.failed) = (Some(how), None),
            Err(e) => {
                tracing::warn!("the made screen could not join that way: {e:#}");
                self.failed = Some((how, format!("{e:#}")));
                // A screen just made is there all the same, the other way.
                self.now = self.now.or(Some(match how {
                    Join::Main => Join::Beside,
                    Join::Beside => Join::Main,
                }));
            }
        }
    }

    /// The made screen went.
    pub fn gone(&mut self) {
        self.now = None;
    }

    /// How it joins now, while there is a made screen.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn now(&self) -> Option<Join> {
        self.now
    }

    /// As the viewer hears of it, given what the system can do.
    pub fn listed(&self, mut main: Offer, mut beside: Offer) -> Joining {
        if let Some((how, why)) = &self.failed {
            let offer = match how {
                Join::Main => &mut main,
                Join::Beside => &mut beside,
            };
            *offer = Offer::No(why.clone());
        }
        Joining {
            now: self.now.or(self.asked),
            main,
            beside,
            held: self.held,
        }
    }
}

/// Whether a logind session of this process is locked. A stand-in machine
/// has no session of its own and is never locked.
#[cfg(target_os = "linux")]
pub fn logind_locked() -> bool {
    use zbus::{blocking::Connection, blocking::Proxy, zvariant::OwnedObjectPath};
    if std::env::var_os("PACE_STANDIN_ONLY").is_some() {
        return false;
    }
    let read = || -> anyhow::Result<bool> {
        let conn = Connection::system()?;
        const LOGIND: &str = "org.freedesktop.login1";
        let manager = Proxy::new(
            &conn,
            LOGIND,
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?;
        let path: OwnedObjectPath = manager.call("GetSessionByPID", &(std::process::id()))?;
        let session = Proxy::new(&conn, LOGIND, path, "org.freedesktop.login1.Session")?;
        Ok(session.get_property("LockedHint")?)
    };
    read().unwrap_or(false)
}

/// The reading on an X11 display, through its screen saver extension.
#[cfg(target_os = "linux")]
pub fn read_x11(display: Option<&str>) -> Reading {
    use x11rb::{connection::Connection as _, protocol::screensaver::ConnectionExt as _};
    let idle = (|| -> anyhow::Result<Duration> {
        let (conn, screen) = x11rb::rust_connection::RustConnection::connect(display)?;
        let root = conn.setup().roots[screen].root;
        conn.screensaver_query_version(1, 1)?.reply()?;
        let info = conn.screensaver_query_info(root)?.reply()?;
        Ok(Duration::from_millis(info.ms_since_user_input as u64))
    })();
    Reading {
        idle: idle.ok(),
        locked: logind_locked(),
    }
}

/// The reading on a Wayland desktop, from what its own session bus says.
#[cfg(target_os = "linux")]
pub fn read_wayland(desktop: crate::wayland::Desktop) -> Reading {
    use crate::wayland::Desktop;
    use zbus::blocking::{Connection, Proxy};
    let idle = (|| -> anyhow::Result<Duration> {
        let conn = Connection::session()?;
        match desktop {
            Desktop::Gnome => {
                let monitor = Proxy::new(
                    &conn,
                    "org.gnome.Mutter.IdleMonitor",
                    "/org/gnome/Mutter/IdleMonitor/Core",
                    "org.gnome.Mutter.IdleMonitor",
                )?;
                let ms: u64 = monitor.call("GetIdletime", &())?;
                Ok(Duration::from_millis(ms))
            }
            Desktop::Kde => {
                let saver = Proxy::new(
                    &conn,
                    "org.freedesktop.ScreenSaver",
                    "/ScreenSaver",
                    "org.freedesktop.ScreenSaver",
                )?;
                let secs: u32 = saver.call("GetSessionIdleTime", &())?;
                Ok(Duration::from_secs(secs as u64))
            }
            _ => anyhow::bail!("this desktop does not say how long it has been idle"),
        }
    })();
    Reading {
        idle: idle.ok(),
        locked: logind_locked(),
    }
}

/// The reading on this Mac.
#[cfg(target_os = "macos")]
pub fn read_mac() -> Reading {
    unsafe extern "C" {
        fn pace_input_idle_seconds() -> f64;
        fn pace_screen_locked() -> std::ffi::c_int;
    }
    // SAFETY: neither takes an argument; both only read session state.
    let (idle, locked) = unsafe { (pace_input_idle_seconds(), pace_screen_locked()) };
    Reading {
        idle: (idle.is_finite() && idle >= 0.0).then(|| Duration::from_secs_f64(idle)),
        locked: locked != 0,
    }
}

/// The reading in this Windows session.
#[cfg(windows)]
pub fn read_windows() -> Reading {
    use windows::Win32::{
        System::SystemInformation::GetTickCount,
        UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
    };
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a local with its size set, as the call requires.
    let idle = unsafe { GetLastInputInfo(&mut info) }.as_bool().then(|| {
        // SAFETY: no arguments. The tick count wraps, and so does this.
        Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(info.dwTime) as u64)
    });
    Reading {
        idle,
        locked: matches!(
            crate::windows::desktop::input_desktop(),
            crate::windows::desktop::InputDesktop::Secure(_)
        ),
    }
}
