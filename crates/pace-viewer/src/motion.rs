//! The kit's motion (`brand/README.md`, "Motion") for both desktop
//! programs: how long each kind of change takes, a value on its way on the
//! kit's curve, and whether the person asked their system for less
//! movement: GNOME's `enable-animations`, KDE Plasma's animation speed,
//! Windows' "Animation effects" and macOS' Reduce Motion. With it on,
//! nothing travels and every change is the kit's short fade.
//!
//! The app (`pace-remote`, egui) and the viewer (`pace-viewer`, SDL) both
//! take their timings from here, over `pace_brand::motion`, and nothing
//! beside it writes a duration or a curve.
//!
//! The setting is read off the window's thread, when a program starts and
//! every few seconds, since no system here says when it changed in a way
//! all of them share.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use pace_brand::motion as kit;
pub use pace_brand::motion::ease;

/// The kinds of change, by what they are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A color, a fill or a border: hover, a press let go, a lamp, a word.
    State,
    /// Something going to a new place: a thumb, the tab block, rows making
    /// room.
    Move,
    /// Something arriving; it leaves with the Leave fade.
    Enter,
}

/// How long a change of `kind` takes, in seconds: toward `on` (arriving)
/// or away from it. With reduced motion on, every change is the fade.
pub fn seconds(kind: Kind, on: bool) -> f32 {
    if reduced() {
        return kit::REDUCED as f32 / 1000.0;
    }
    let ms = match (kind, on) {
        (Kind::State, _) => kit::STATE,
        (Kind::Move, _) => kit::MOVE,
        (Kind::Enter, true) => kit::ENTER,
        (Kind::Enter, false) => kit::LEAVE,
    };
    ms as f32 / 1000.0
}

/// How far something floating travels as it arrives, in points: nothing
/// with reduced motion on.
pub fn rise() -> f32 {
    if reduced() { 0.0 } else { kit::RISE }
}

/// Whether a thing travels to its new place (a row making room, the tab
/// block), or is simply there: with reduced motion on, it is there.
pub fn travels() -> bool {
    !reduced()
}

/// The spinner's angle, in turns, at `seconds` on any steady clock: one
/// turn a second, or one in three with reduced motion on.
pub fn spinner_turns(seconds: f64) -> f32 {
    let turn = if reduced() {
        kit::SPINNER_REDUCED
    } else {
        kit::SPINNER_TURN
    };
    (seconds * 1000.0 / turn as f64).fract() as f32
}

/// Seconds on this program's steady clock, for a `Tween` kept by a window
/// that has no clock of its own (the viewer's).
pub fn now() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_secs_f64()
}

/// How far an arrival that began `since` seconds ago has come (0 to 1),
/// and how far a leaving that began `gone` seconds ago has gone: for
/// something whose own times say when it came and when it goes (a notice).
pub fn arrived(since: f64) -> f32 {
    let length = seconds(Kind::Enter, true) as f64;
    ease((since / length.max(0.001)).clamp(0.0, 1.0) as f32)
}

/// How far a leaving that began `gone` seconds ago has gone (0 to 1).
pub fn left(gone: f64) -> f32 {
    let length = seconds(Kind::Enter, false) as f64;
    ease((gone / length.max(0.001)).clamp(0.0, 1.0) as f32)
}

/// A value on its way to a target on the kit's curve. Times are seconds on
/// any steady clock the caller keeps (egui's input time, or the time since
/// a window opened).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    from: f32,
    to: f32,
    start: f64,
    length: f32,
}

impl Tween {
    /// Already at `value`.
    pub const fn at(value: f32) -> Self {
        Self {
            from: value,
            to: value,
            start: 0.0,
            length: 0.0,
        }
    }

    /// Where it is at `now`.
    pub fn value(&self, now: f64) -> f32 {
        let t = self.progress(now);
        self.from + (self.to - self.from) * ease(t)
    }

    fn progress(&self, now: f64) -> f32 {
        if self.length <= 0.0 {
            1.0
        } else {
            ((now - self.start) / self.length as f64).clamp(0.0, 1.0) as f32
        }
    }

    /// Whether it is still on its way at `now`: something that moves asks
    /// for frames only then.
    pub fn moving(&self, now: f64) -> bool {
        self.from != self.to && self.progress(now) < 1.0
    }

    /// Sends it to `target` over `seconds`, from wherever it is at `now`:
    /// a change part-way turns around in place.
    pub fn go(&mut self, target: f32, now: f64, seconds: f32) {
        if target == self.to {
            return;
        }
        *self = Self {
            from: self.value(now),
            to: target,
            start: now,
            length: seconds,
        };
    }

    /// Puts it at `value` at once.
    pub fn jump(&mut self, value: f32) {
        *self = Self::at(value);
    }

    /// Sends it toward 1 (`on`) or 0 with `kind`'s timing: an arrival in
    /// its time, a leaving in the Leave fade.
    pub fn toward(&mut self, on: bool, now: f64, kind: Kind) {
        self.go(if on { 1.0 } else { 0.0 }, now, seconds(kind, on));
    }
}

impl Default for Tween {
    fn default() -> Self {
        Self::at(0.0)
    }
}

/// How often the setting is read again.
const EVERY: Duration = Duration::from_secs(5);

static REDUCED: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);
static CHANGED: AtomicBool = AtomicBool::new(false);

/// Whether movement is to be reduced.
pub fn reduced() -> bool {
    REDUCED.load(Ordering::Relaxed)
}

/// Whether the setting changed since this was last asked.
pub fn changed() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}

/// Reads the setting now, then keeps it current, calling `woken` (to draw
/// again) when it changes. Only the first call starts the watch.
pub fn watch(woken: impl Fn() + Send + 'static) {
    let now = read();
    REDUCED.store(now, Ordering::Relaxed);
    if WATCHING.swap(true, Ordering::Relaxed) {
        return;
    }
    tracing::info!("reduced motion: {}", if now { "on" } else { "off" });
    let _ = std::thread::Builder::new()
        .name("reduced-motion".into())
        .spawn(move || {
            loop {
                std::thread::sleep(EVERY);
                let now = read();
                if REDUCED.swap(now, Ordering::Relaxed) != now {
                    tracing::info!("reduced motion: {}", if now { "on" } else { "off" });
                    CHANGED.store(true, Ordering::Relaxed);
                    woken();
                }
            }
        });
}

#[cfg(target_os = "linux")]
fn read() -> bool {
    kde_says_reduced()
        .or_else(gnome_says_reduced)
        .unwrap_or(false)
}

/// KDE Plasma keeps a speed for its animations, 0 meaning instant.
#[cfg(target_os = "linux")]
fn kde_says_reduced() -> Option<bool> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
    let text = std::fs::read_to_string(config.join("kdeglobals")).ok()?;
    let mut in_kde = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_kde = line == "[KDE]";
        } else if in_kde && let Some(value) = line.strip_prefix("AnimationDurationFactor=") {
            return Some(value.trim().parse::<f32>().ok()? == 0.0);
        }
    }
    None
}

/// GNOME's switch, through `gsettings`. A stand-in machine asks it only
/// of a settings backend of its own, never the person's desktop.
#[cfg(target_os = "linux")]
fn gnome_says_reduced() -> Option<bool> {
    let private = std::env::var("GSETTINGS_BACKEND").is_ok_and(|b| b == "keyfile" || b == "memory");
    if pace_network::standin::only() && !private {
        return None;
    }
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "false" => Some(true),
        "true" => Some(false),
        _ => None,
    }
}

#[cfg(windows)]
fn read() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut animate = windows::core::BOOL(1);
    // SAFETY: this query writes one BOOL to the pointer it is given.
    let done = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut animate).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    done.is_ok() && !animate.as_bool()
}

#[cfg(target_os = "macos")]
fn read() -> bool {
    use objc2::{class, msg_send, runtime::AnyObject};
    // SAFETY: `sharedWorkspace` is a class method returning a live object,
    // and this property is a plain BOOL on it, readable from any thread.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return false;
        }
        msg_send![workspace, accessibilityDisplayShouldReduceMotion]
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn read() -> bool {
    false
}
