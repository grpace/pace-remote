//! What a session needs from the operating system, in one shape for every
//! platform: capture the screen, inject input, and watch the pointer's
//! shape. Each platform implements the three traits below, and the type
//! aliases at the bottom pick this build's implementations, so the session
//! and the commands never name X11 or Windows types.
//!
//! - Linux, chosen at run time (`linux`): on X11 `capture::X11Capture`
//!   (MIT-SHM and XDamage), `inject::X11Input` (XTEST) and
//!   `cursor::CursorWatcher` (XFIXES); on Wayland the desktop portal's
//!   `wayland::capture::WaylandCapture` (PipeWire),
//!   `wayland::input::WaylandInput` (RemoteDesktop) and
//!   `wayland::cursor::WaylandPointer` (the stream's cursor metadata).
//! - Windows: `windows::capture::WinCapture` (Desktop Duplication, GDI as
//!   the fallback), `windows::input::WinInput` (`SendInput`) and
//!   `windows::cursor::CursorWatcher`.
//! - macOS: `macos::capture::MacCapture` (ScreenCaptureKit),
//!   `macos::input::MacInput` (CGEvent) and `macos::cursor::CursorWatcher`
//!   (AppKit).
//!
//! The clipboard has a fourth trait, `SystemClipboard`: X11 selections on
//! Linux (`pace_clipboard::x11::X11Clipboard`), the Win32 clipboard on Windows
//! (`pace_clipboard::windows::WinClipboard`), and the general pasteboard on
//! macOS (`macos::clipboard::MacClipboard`).
//!
//! Sound has a fifth trait, `SoundCapture`: `linux::audio_pulse::PulseCapture` on
//! Linux, `windows::audio::WasapiLoopback` on Windows,
//! and `macos::audio::MacSound` (ScreenCaptureKit) on macOS.
//!
//! Game controllers have a sixth, `VirtualGamepads`: `uinput::UinputPads`
//! on Linux (a DualShock 4 through `uhid` where it can), `windows::gamepad::ViGEmPads` (the ViGEmBus driver, when it
//! is installed) on Windows, and `macos::gamepad::MacPads` (a virtual
//! DualShock 4 through IOKit, for a build Apple entitled to make one) on
//! macOS.

pub use crate::display::ViewerScreen;
pub use crate::encode::Rect;
pub use pace_protocol::monitor::{Join, Monitor, Monitors, Shown};
use pace_protocol::{
    control::Control,
    input::{InputEvent, pixel_to_wire, wire_to_pixel},
};
use std::{sync::atomic::AtomicBool, time::Instant};

/// Pixels of one rectangle of the screen: packed BGRX rows, `stride` bytes
/// apart, with no padding beyond the rectangle. The fourth byte of each
/// pixel is undefined.
pub struct Grab<'a> {
    pub rect: Rect,
    pub pixels: &'a [u8],
    pub stride: usize,
}

impl Grab<'_> {
    /// Whether this grab carries no pixels because the encoder reads the
    /// picture where the capture keeps it (`ScreenCapture::set_direct`):
    /// `rect` still says what changed.
    pub fn in_place(&self) -> bool {
        self.pixels.is_empty()
    }
}

/// Where the shared screen sits on the desktop, in the desktop's pixels:
/// the monitor shown, or the whole desktop when every monitor is. The
/// desktop spans every monitor and can start left of or above the primary
/// one (on Windows, and on X11 for a monitor that is not at the root
/// window's corner), so `left` and `top` can be anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopArea {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// One monitor's part of the shared screen, for placing the pointer: where
/// it is on the desktop (in `area`'s coordinates), and where that is in
/// the captured source that shows it, which a backend that addresses input
/// per source needs (a Wayland stream, a Mac display). On X11 and Windows
/// the desktop's coordinates are the input's, and only `area` matters: it
/// keeps a pointer aimed at a gap between monitors on a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    pub area: DesktopArea,
    /// The source: a Wayland stream's index, a Mac display's ID; 0
    /// elsewhere.
    pub key: u32,
    /// The piece's corner within the source's picture, and that picture's
    /// whole size, in physical pixels.
    pub within: (u32, u32),
    pub source: (u32, u32),
}

impl Piece {
    /// The whole of `area` as one piece of a source of its own.
    pub fn whole(area: DesktopArea) -> Self {
        Piece {
            area,
            key: 0,
            within: (0, 0),
            source: (area.width, area.height),
        }
    }

    /// Where desktop pixel `p` (inside this piece) is in the source's
    /// picture, as a fraction of its width and height.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn fraction(&self, p: (i32, i32)) -> (f64, f64) {
        let x = self.within.0 as f64 + (p.0 - self.area.left) as f64;
        let y = self.within.1 as f64 + (p.1 - self.area.top) as f64;
        (
            x / self.source.0.max(1) as f64,
            y / self.source.1.max(1) as f64,
        )
    }

    fn proto(&self) -> pace_protocol::monitor::Area {
        pace_protocol::monitor::Area {
            x: self.area.left,
            y: self.area.top,
            width: self.area.width,
            height: self.area.height,
        }
    }
}

impl DesktopArea {
    pub fn of(a: pace_protocol::monitor::Area) -> Self {
        DesktopArea {
            left: a.x,
            top: a.y,
            width: a.width,
            height: a.height,
        }
    }
}

/// Which screen to share: on Linux an X display or the Wayland session.
/// The command line takes it as options, so a platform with nothing to
/// choose has no options.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Default, clap::Args)]
#[group(skip)]
pub struct Screen {
    /// X display to share. By default $DISPLAY.
    #[arg(long)]
    pub display: Option<String>,
    /// Display server to share: Wayland (through the desktop portal) when
    /// $WAYLAND_DISPLAY is set and no --display was given, X11 otherwise.
    #[arg(long, value_enum)]
    pub backend: Option<crate::linux::Backend>,
    /// The host's data directory, where Wayland keeps the owner's consent.
    /// Set by the program, not a flag.
    #[arg(skip)]
    pub data_dir: Option<std::path::PathBuf>,
    /// The highest frame rate to ask of a Wayland compositor: the host's
    /// `fps` setting. Set by the program, not a flag.
    #[arg(skip)]
    pub max_fps: Option<u32>,
    /// On Wayland, the sharing session one picture's capture reads, which
    /// its input and pointer follow: each picture has its own
    /// (`Screen::for_picture`). Set by the program, not a flag.
    #[arg(skip)]
    pub lane: crate::wayland::sharing::Lane,
}

/// Which screen to share: on Windows, the signed-in session this program
/// runs in. Which of its monitors is the viewer's choice.
#[cfg(windows)]
#[derive(Debug, Clone, Default, clap::Args)]
#[group(skip)]
pub struct Screen {}

/// Which screen to share: on macOS, the signed-in user's. Which display
/// is the viewer's choice.
#[cfg(target_os = "macos")]
#[derive(Debug, Clone, Default, clap::Args)]
#[group(skip)]
pub struct Screen {}

#[cfg(not(target_os = "linux"))]
impl Screen {
    /// This screen for a picture of its own: nothing of it is one
    /// picture's alone here.
    pub fn for_picture(&self) -> Self {
        self.clone()
    }
}

/// Reads the screen. Grabs copy what changed out as packed BGRX, which is
/// what the encoders take.
pub trait ScreenCapture: Sized + Send + 'static {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self>;
    /// How the screen is read, in a few words, for logs and `doctor`.
    fn describe(&self) -> String;
    /// Width of what is captured. Even, as H.264 4:2:0 needs.
    fn width(&self) -> u32;
    /// Height of what is captured. Even, like the width.
    fn height(&self) -> u32;
    /// Where the captured screen sits on the desktop, for placing the
    /// pointer.
    fn area(&self) -> DesktopArea;
    /// Waits until the screen changes or `deadline` passes. Returns whether
    /// it changed. A pointer that only moved is not a change, unless the
    /// picture carries it (`draw_pointer`).
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool>;
    /// Whether a grab reads the screen as it is when it is made, not as the
    /// last `wait_for_change` found it: looking for a change sooner then
    /// costs a grab nothing. A capture handed its pictures (a PipeWire
    /// stream) holds the one it took at the look.
    fn grabs_now(&self) -> bool {
        false
    }
    /// When the change the last `wait_for_change` saw arrived, where the
    /// capture knows: it may have waited already. `None` where it does not,
    /// and once asked.
    fn arrived(&mut self) -> Option<Instant> {
        None
    }
    /// Grabs the whole screen.
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>>;
    /// Grabs the smallest rectangle holding everything that changed since
    /// the last grab. `None` when nothing did.
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>>;
    /// The memory every grab is written into, when there is one fixed
    /// buffer, for an encoder that copies to a GPU to page-lock. Valid
    /// until the capture is dropped or `resize` is called.
    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        None
    }
    /// Where an encoder can find this capture's picture without it being
    /// copied through system memory: on the GPU that shows the screen, or
    /// in the helper process the capture runs in. `Link::None` when grabs
    /// are the only way, which is the case everywhere but Windows. Asked
    /// each time an encoder is opened; may allocate.
    fn link(&mut self) -> crate::encode::Link {
        crate::encode::Link::None
    }
    /// Told after an encoder was opened with `link`: whether it reads the
    /// picture in place. While it does, grabs carry no pixels
    /// (`Grab::in_place`) and only say what changed.
    fn set_direct(&mut self, _direct: bool) -> anyhow::Result<()> {
        Ok(())
    }
    /// Sends frames no larger than `limit` (width, height), scaled down to
    /// fit with the screen's shape, when this capture can scale cheaply
    /// (on the GPU). Returns whether it does. `width`, `height` and grabs
    /// then follow the scaled frames; `area` stays the screen's own
    /// pixels, which input is placed in. Kept across `resize`. Called
    /// again mid-session, with the encoder open, when the viewer's screen
    /// changes size: it must keep the memory `pinnable_memory` names.
    fn fit_within(&mut self, _limit: (u32, u32)) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// The size this capture would have fitted within `limit`
    /// (`fit_within`, and `resize` where that takes one): what an encoder
    /// opened ahead of the change is made for. A guess that turns out wrong
    /// costs that encoder, nothing else. Every monitor as one picture is
    /// put together at its own size by every capture here.
    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        let list = self.monitors();
        let area = self.area();
        if list.shown == Shown::All && list.monitors.len() > 1 {
            crate::composite::all_size((area.width, area.height), Some(limit))
        } else {
            (self.width(), self.height())
        }
    }
    /// Whether the screen's size (or place on the desktop) changed since
    /// the capture opened or last `resize`d. Noticed while waiting for a
    /// change; `width`, `height` and grabs keep the old size until `resize`.
    fn resized(&self) -> bool;
    /// Starts capturing at the screen's new size, taken from the screen's
    /// pixels, and shows what `show` last asked for. Frees the memory
    /// `pinnable_memory` named, so whatever page-locked it must let go
    /// first. The next grab must be `grab_all`.
    fn resize(&mut self) -> anyhow::Result<()>;
    /// Follows a change `resized` noticed in place, when it keeps the
    /// capture's size and the memory `pinnable_memory` names (and the
    /// `link`): another monitor of the same size was chosen, and nothing
    /// else changed. Returns whether it did; the encoder then stays open,
    /// and only a keyframe of the new monitor is owed. When it returns
    /// false nothing changed, and `resize` follows. The next grab must be
    /// `grab_all`. By default it never does.
    fn retarget(&mut self) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// The monitors this capture can show, and what it shows now (as of
    /// the last `resize`). Read only when `monitors_epoch` moves, so it may
    /// allocate. By default the one screen captured, which a viewer cannot
    /// change.
    fn monitors(&self) -> Monitors {
        let area = self.area();
        Monitors {
            one_screen: None,
            monitors: vec![Monitor {
                id: "screen".into(),
                name: "Screen".into(),
                x: area.left,
                y: area.top,
                width: area.width,
                height: area.height,
                primary: true,
                arranged: None,
            }],
            shown: Shown::Monitor("screen".into()),
            all: false,
            chosen_on_host: false,
            all_size: None,
            added: None,
            join: None,
            fitted: None,
            privacy: None,
            withheld: None,
            only_screen: false,
        }
    }
    /// The monitors the picture shows now and where each is in its source,
    /// for input (as of the last `resize`). Read only after a resize, so
    /// it may allocate. By default the one screen captured.
    fn pieces(&self) -> Vec<Piece> {
        vec![Piece::whole(self.area())]
    }
    /// Counts changes to `monitors`: a monitor plugged in, unplugged,
    /// turned or resized, or another one shown. Read once a frame, so it
    /// must be cheap; a capture notices changes while it waits.
    fn monitors_epoch(&self) -> u32 {
        0
    }
    /// Shows `wanted` from the next `resize`, or what it falls back to
    /// when this capture cannot show it (`Monitors::resolve`). Returns
    /// whether that changes what is captured, in which case `resized`
    /// turns true.
    fn show(&mut self, _wanted: &Shown) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// Told the viewer's own screen, before the first `show` and again
    /// when it changes: what a screen made for the viewer
    /// (`Shown::Fitted`, `crate::display`) is sized by. Returns whether a
    /// made screen being shown now changes size, in which case `resized`
    /// turns true.
    fn set_viewer(&mut self, _viewer: ViewerScreen) -> anyhow::Result<bool> {
        Ok(false)
    }
    /// Blanks the computer's own monitors (the privacy screen), or shows
    /// them again. Never fails the session: what came of it is in
    /// `monitors().privacy`, and `monitors_epoch` moves. They are shown
    /// again when the capture is dropped.
    fn set_privacy(&mut self, _on: bool) {}
    /// Draws the pointer into the picture, or stops (a viewer that shows
    /// the computer's own pointer, `Control::DrawPointer`). Returns whether
    /// the picture carries it now: false when off, and where this capture
    /// cannot (the viewers then draw it themselves). While it does, a
    /// pointer that moved is a change of the picture.
    fn draw_pointer(&mut self, _on: bool) -> bool {
        false
    }
    /// One Screen (`crate::display::one`): the desktop keeps just the
    /// screen shown now, the others turned off, or (`None`) has them all
    /// back. Never fails the session: what came of it is in
    /// `monitors().one_screen`, and `monitors_epoch` moves. Everything
    /// comes back when the capture is dropped.
    fn set_one_screen(&mut self, _want: Option<crate::display::one::Want>) {}
    /// How a made screen joins the desktop (`crate::display::join`): told
    /// before the first `show`, and again when a viewer says. `how` is the
    /// viewer's word, if any, and `soft` that it is only what was
    /// remembered, which main gives way on over a computer in use.
    /// `private` is whether the viewer asked for the privacy screen. What
    /// came of it is in `monitors().join`, and `monitors_epoch` moves.
    fn set_join(&mut self, _how: Option<Join>, _soft: bool, _private: bool) {}

    /// Whether someone is using the computer now, by its own keyboard and
    /// mouse (`crate::display::join`). A capture that cannot say answers
    /// yes, so the viewer asks before taking the panel from them.
    fn someone_here(&mut self) -> bool {
        true
    }

    /// Whether the picture is black because the screen the session chose
    /// is not there (`crate::display::withhold`): the viewer's keyboard
    /// and mouse then reach nothing. As of the last `resize`.
    fn withheld(&self) -> bool {
        false
    }

    /// The id the system lists the screen this capture made for its viewer
    /// under, as one of its monitors, while there is one: another picture's
    /// capture sees it so (`crate::display::made`).
    fn made_id(&self) -> Option<String> {
        None
    }

    /// Told the stream's frame rate when it changes. A capture that reads
    /// the screen at a pace of its own (a Mac's) reads it no faster than
    /// the stream needs; kept across `resize`.
    fn pace(&mut self, _fps: u32) {}
}

/// Injects the viewer's mouse and keyboard. Calls may block (Windows paces
/// typed text), so a session runs the injector on a thread of its own.
pub trait InputInjector: Sized {
    /// `area` is the shared screen's place on the desktop, from the
    /// capture.
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self>;
    /// Applies or queues one event. Call `flush` after a batch.
    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()>;
    fn flush(&mut self) -> anyhow::Result<()>;
    /// The shared screen moved or changed size (a new capture `area`), and
    /// the monitors it shows (`ScreenCapture::pieces`).
    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>);
    /// Releases every key and button still held, so a dropped session
    /// never leaves one stuck down.
    fn release_all(&mut self);
    /// Whether the events applied from here on are a guest's, which may
    /// land only on the person's own desktop. An injector that can tell
    /// at the moment it injects that the desktop is not on the screen
    /// (Windows' secure desktop, which a system service's helper can
    /// follow onto) drops them there; others are held to the picture's
    /// gate alone (`picture::gate`).
    fn for_guest(&mut self, _guest: bool) -> anyhow::Result<()> {
        Ok(())
    }
}

/// Whether this host is told which screen the computer shows (its
/// sign-in screen, its lock screen, a permission prompt or the desktop):
/// a system service, started with the computer. Its guests then see and
/// use nothing until it is told the desktop (`picture::gate`).
pub fn screen_told() -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use crate::system::in_service;
    #[cfg(windows)]
    use crate::windows::remote::in_service;
    in_service()
}

/// Reports the pointer's shape, which the viewer draws itself.
pub trait PointerWatcher: Sized {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self>;
    /// Calls `send` with the pointer's shape now and after every change,
    /// until `stop` is set or `send` returns false.
    fn watch(self, stop: &AtomicBool, send: impl FnMut(Control) -> bool) -> anyhow::Result<()>;
}

/// Where the pointer is, as a system says it.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum PointerAt {
    /// In the desktop's pixels, as `DesktopArea` counts them.
    Desktop(i32, i32),
    /// As fractions of the width and height of what the picture shows:
    /// below 0 or above 1 when it is off it.
    Picture(f64, f64),
}

/// Says where the pointer is, for viewers that are not the one moving it
/// (`crate::picture::place`): a device that is only watching, and every
/// viewer while someone at the computer moves the mouse. Asked about
/// sixty times a second while there is someone to tell, so it must be
/// cheap. A system that cannot say is no failure: viewers are then told
/// where another viewer last put the pointer, which is all they need to
/// follow each other.
pub trait PointerPlace: Sized {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self>;
    /// Where the pointer is now; `None` when the system does not say.
    fn at(&mut self) -> Option<PointerAt>;
}

/// Where something outside this process last said the pointer is: for a
/// system service, whose screen is read by a helper or from the console.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub mod told {
    use super::PointerAt;
    use std::sync::Mutex;

    static AT: Mutex<Option<PointerAt>> = Mutex::new(None);

    /// Notes where it is; `None` when nothing can say anymore.
    pub fn say(at: Option<PointerAt>) {
        *AT.lock().unwrap_or_else(|e| e.into_inner()) = at;
    }

    pub fn read() -> Option<PointerAt> {
        *AT.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Watches where the keyboard's focus is, for a phone's keyboard
/// (`crate::focus`). A system that cannot tell gives an error or stays
/// silent, and the viewer goes on without hints.
pub trait FocusWatcher: Sized {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self>;
    /// Calls `send` when the focus or the caret moves, until `stop` is set
    /// or `send` returns false.
    fn watch(
        self,
        stop: &AtomicBool,
        send: impl FnMut(crate::focus::Focused) -> bool,
    ) -> anyhow::Result<()>;
}

/// The system clipboard, shared with the viewer. One thread holds it for
/// the life of the process (`crate::clipboard`), so what a viewer put on
/// it stays pasteable after the session ends.
///
/// What it does is [`pace_clipboard::Board`]'s: waiting for a change, reading,
/// setting (a paste pressed for a viewer waits on that:
/// `Share::ClipboardSet`), and claiming for content fetched on paste.
pub trait SystemClipboard: pace_clipboard::Board + Sized {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self>;
}

/// Records what this computer's speakers play: the loopback of the
/// default output device. Reads block, so a session runs it on a thread
/// of its own.
pub trait SoundCapture: Sized + Send + 'static {
    /// Opens the default output's loopback, or `source` (a device name, for
    /// testing). Every read fills one frame of `frame_samples` per channel.
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self>;
    /// What is captured, in a few words, for logs and `doctor`.
    fn describe(&self) -> String;
    /// Fills `out` with the next frame: 48 kHz stereo, interleaved `f32`.
    /// Returns how long ago its first sample was played, as near as the
    /// platform says, or `None` when nothing is playing and no frame came
    /// for a while (so the caller can check whether to stop).
    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<std::time::Duration>>;
}

/// Virtual game controllers that games on this computer take for real
/// ones. Used from one thread, the session's controller thread.
pub trait VirtualGamepads: Sized {
    /// Gets ready to make controllers, or says why this computer cannot
    /// (for the viewer and `doctor`).
    fn open() -> anyhow::Result<Self>;
    /// How controllers are made, in a few words, for logs and `doctor`.
    fn describe(&self) -> String;
    /// Whether rumble from games is passed back.
    fn rumble(&self) -> bool;
    /// Plugs in a controller of `kind` (or the nearest this platform
    /// presents) in `slot`, at rest. `caps` (`gamepad::caps` bits) is what
    /// the viewer's controller has, so nothing it lacks is made.
    fn add(
        &mut self,
        slot: u8,
        kind: pace_protocol::gamepad::GamepadKind,
        caps: u16,
    ) -> anyhow::Result<()>;
    /// What the virtual controller in `slot` carries of its motion and
    /// touch. Nothing, where the platform cannot present them.
    fn features(&self, _slot: u8) -> crate::gamepad::PadFeatures {
        crate::gamepad::PadFeatures::default()
    }
    /// Sets the motion and fingers of the controller in `slot`. Only
    /// called for what `features` said it carries.
    fn set_sensors(
        &mut self,
        _slot: u8,
        _sensors: &pace_protocol::gamepad::PadSensors,
    ) -> anyhow::Result<()> {
        Ok(())
    }
    /// Sets every control of the controller in `slot`.
    fn set(&mut self, slot: u8, state: &pace_protocol::gamepad::GamepadState)
    -> anyhow::Result<()>;
    /// Unplugs the controller in `slot`, if there is one.
    fn remove(&mut self, slot: u8);
    /// Adds to `out` the rumble games asked of each controller since the
    /// last call. Also answers whatever the platform needs answered for
    /// games to set rumble up, so call it often while controllers exist.
    fn poll_rumble(&mut self, out: &mut Vec<(u8, crate::gamepad::Rumble)>);
    /// Adds to `out` the color games set on each controller's light since
    /// the last call, where the platform hears of it.
    fn poll_lights(&mut self, _out: &mut Vec<(u8, [u8; 3])>) {}
}

#[cfg(target_os = "linux")]
pub type Gamepads = crate::uinput::UinputPads;
#[cfg(windows)]
pub type Gamepads = crate::windows::gamepad::ViGEmPads;
#[cfg(target_os = "macos")]
pub type Gamepads = crate::macos::gamepad::MacPads;

#[cfg(target_os = "linux")]
pub type Sound = crate::linux::Sound;
#[cfg(windows)]
pub type Sound = crate::windows::remote::Sound;
#[cfg(target_os = "macos")]
pub type Sound = crate::system::mac::Sound;

// Every capture is under `display::withhold`, which sends a session the
// screen it chose or black, never a monitor it did not choose.
#[cfg(target_os = "linux")]
pub type Capture = crate::display::withhold::Withhold<crate::linux::Capture>;
#[cfg(target_os = "linux")]
pub type Input = crate::linux::Input;
#[cfg(target_os = "linux")]
pub type Pointer = crate::linux::Pointer;

// On Windows each is the local implementation in the user's session, and
// one that forwards to a helper in the console session when this process
// is the service (`windows::remote`).
#[cfg(windows)]
pub type Capture = crate::display::withhold::Withhold<crate::windows::remote::Capture>;
#[cfg(windows)]
pub type Input = crate::windows::remote::Input;
#[cfg(windows)]
pub type Pointer = crate::windows::remote::Pointer;

// On a Mac each is the local implementation in a person's own session,
// and in the system service one that asks whichever helper has the screen
// (`system::mac`).
#[cfg(target_os = "macos")]
pub type Capture = crate::display::withhold::Withhold<crate::system::mac::Capture>;
#[cfg(target_os = "macos")]
pub type Input = crate::system::mac::Input;
#[cfg(target_os = "macos")]
pub type Pointer = crate::system::mac::Pointer;
#[cfg(target_os = "linux")]
pub type Place = crate::linux::Place;
#[cfg(windows)]
pub type Place = crate::windows::remote::Place;
#[cfg(target_os = "macos")]
pub type Place = crate::system::mac::Place;
#[cfg(target_os = "linux")]
pub type Focus = crate::linux::Focus;
#[cfg(windows)]
pub type Focus = crate::windows::remote::Focus;
#[cfg(target_os = "macos")]
pub type Focus = crate::system::mac::Focus;
#[cfg(target_os = "linux")]
pub type Clipboard = crate::linux::Clipboard;
#[cfg(windows)]
pub type Clipboard = crate::windows::remote::Clipboard;
#[cfg(target_os = "macos")]
pub type Clipboard = crate::system::mac::Clipboard;

/// Whether an error came from this machine (the display, the window
/// system, the Wayland portal) rather than from the connection, whose
/// errors only mean the viewer went away.
#[cfg(target_os = "linux")]
pub fn is_local_failure(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<x11rb::errors::ConnectionError>().is_some()
            || c.downcast_ref::<x11rb::errors::ReplyError>().is_some()
            || c.downcast_ref::<crate::wayland::Failure>().is_some()
            || c.downcast_ref::<crate::system::Failure>().is_some()
    })
}

/// Whether an error came from this machine (a Windows call) rather than
/// from the connection, whose errors only mean the viewer went away.
#[cfg(windows)]
pub fn is_local_failure(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<windows::core::Error>().is_some()
            || c.downcast_ref::<crate::windows::remote::HelperFailure>()
                .is_some()
    })
}

/// Whether an error came from this machine (the capture, the window
/// server) rather than from the connection, whose errors only mean the
/// viewer went away.
#[cfg(target_os = "macos")]
pub fn is_local_failure(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<crate::macos::LocalFailure>().is_some()
            || c.downcast_ref::<crate::system::Failure>().is_some()
    })
}

/// Whether an error means the display itself went away (on Linux, the X
/// server closed the connection: it stopped or restarted), as opposed to
/// a refusal or a fault in this program.
#[cfg(target_os = "linux")]
pub fn display_lost(e: &anyhow::Error) -> bool {
    use x11rb::errors::{ConnectionError, ReplyError, ReplyOrIdError};
    e.chain().any(|c| {
        c.downcast_ref::<ConnectionError>().is_some()
            || matches!(
                c.downcast_ref::<ReplyError>(),
                Some(ReplyError::ConnectionError(_))
            )
            || matches!(
                c.downcast_ref::<ReplyOrIdError>(),
                Some(ReplyOrIdError::ConnectionError(_))
            )
    })
}

/// Whether an error means the display itself went away. On Windows a lost
/// display (a mode change, the secure desktop) pauses capture instead.
#[cfg(windows)]
pub fn display_lost(_: &anyhow::Error) -> bool {
    false
}

/// Whether an error means the display itself went away. On macOS a
/// stopped capture is reported as what it is.
#[cfg(target_os = "macos")]
pub fn display_lost(_: &anyhow::Error) -> bool {
    false
}

/// `size` scaled down to fit inside `limit`, keeping its shape, or `size`
/// itself when it fits (with even sides, as H.264 4:2:0 needs). A scaled
/// size is a multiple of 16 wide and 8 high: NVIDIA's Vulkan decoder
/// garbled VideoToolbox's HEVC at 1670x1080 and 1664x1076 but not at
/// 2464x1592, and whole blocks suit every encoder. Rounding the height
/// changes the shape by at most 4 pixels in its height; the capture
/// stretches to fill the frame, so the stream still covers the whole
/// screen and pointer fractions land where they should.
///
/// A scaled size is never larger than `size` on either side (the encoders
/// only scale down) and never under [`MIN_SIDE`] on either side, however
/// small the limit.
pub fn fit_within(size: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    const MIN: u64 = MIN_SIDE as u64;
    let (w, h) = (size.0.max(MIN_SIDE) as u64, size.1.max(MIN_SIDE) as u64);
    let (lw, lh) = (limit.0.max(MIN_SIDE) as u64, limit.1.max(MIN_SIDE) as u64);
    if w <= lw && h <= lh {
        return (size.0 & !1, size.1 & !1);
    }
    // The widest width, in steps of 16, whose height (same shape, to the
    // nearest 8) fits both the limit and the source: rounding up to the
    // nearest 8 could otherwise pass the source's own height.
    let most = (lh.min(h) & !7).max(MIN);
    let height = |fw: u64| ((fw * h + w / 2) / w + 4) / 8 * 8;
    let mut fw = (lw.min(w) & !15).max(MIN);
    while fw > MIN && height(fw) > most {
        fw -= 16;
    }
    (fw as u32, height(fw).clamp(MIN, most) as u32)
}

/// The smallest side [`fit_within`] makes: every encoder takes a picture
/// this size (Windows' shared GPU texture refuses anything smaller).
pub const MIN_SIDE: u32 = 16;

/// The desktop pixel a wire pointer position (0 to 65535 across the
/// picture) lands on, for a picture of `screen`: the monitor shown, or the
/// whole desktop. Both edges are reachable, and no position lands outside
/// `screen`, so a pointer aimed at one monitor never reaches its neighbor.
pub fn pointer_to_desktop(x: u16, y: u16, screen: DesktopArea) -> (i32, i32) {
    (
        screen.left + wire_to_pixel(x, screen.width) as i32,
        screen.top + wire_to_pixel(y, screen.height) as i32,
    )
}

/// The desktop pixel a wire pointer position lands on, and the monitor
/// (piece) holding it: `pointer_to_desktop` across the whole picture, then,
/// for a position in a gap between monitors of different sizes (black in
/// the picture), the nearest pixel of the nearest monitor, where the
/// computer's own mouse would stop. With no pieces, the pixel as it is.
pub fn pointer_to_piece(
    x: u16,
    y: u16,
    screen: DesktopArea,
    pieces: &[Piece],
) -> (Option<&Piece>, (i32, i32)) {
    let p = pointer_to_desktop(x, y, screen);
    let mut best: Option<(u64, usize, (i32, i32))> = None;
    for (i, piece) in pieces.iter().enumerate() {
        let (at, d) = piece.proto().nearest(p.0, p.1);
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, i, at));
        }
    }
    match best {
        Some((_, i, at)) => (Some(&pieces[i]), at),
        None => (None, p),
    }
}

/// The wire pointer position that lands on a desktop pixel: the inverse of
/// `pointer_to_desktop`, for tests and test commands that act as a viewer
/// would.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn desktop_to_pointer(px: i32, py: i32, screen: DesktopArea) -> (u16, u16) {
    let wire = |p: i32, origin: i32, size: u32| {
        pixel_to_wire((p - origin).clamp(0, size.max(1) as i32 - 1) as u32, size)
    };
    (
        wire(px, screen.left, screen.width),
        wire(py, screen.top, screen.height),
    )
}

/// This machine's name, which the viewer shows.
pub fn hostname() -> String {
    pace_network::hostname().unwrap_or_else(|| "host".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pixel_a_viewer_points_at_is_the_one_hit() {
        for size in [2u32, 7, 768, 1080, 1366, 1920, 2560, 3840, 7680] {
            for p in 0..size {
                // The viewer's own arithmetic, in f32, for a window the size
                // of the stream (pace-viewer's `Placement::normalize`).
                let sent = ((p as f32 / size as f32).clamp(0.0, 1.0) * 65535.0).round() as u16;
                assert_eq!(wire_to_pixel(sent, size), p, "pixel {p} of {size}");
                assert_eq!(wire_to_pixel(pixel_to_wire(p, size), size), p);
            }
            // The far edge is the last pixel, not one past it.
            assert_eq!(wire_to_pixel(65535, size), size - 1);
            assert_eq!(wire_to_pixel(0, size), 0);
        }
    }

    /// A desk of three monitors of different sizes and places, one left of
    /// and above the primary, as X11 and Windows lay them out: a click
    /// aimed at any pixel of the monitor shown lands on that pixel of the
    /// desktop, never on a neighbor, and the same holds for the whole
    /// desktop shown as one picture.
    #[test]
    fn a_click_lands_on_the_monitor_shown_and_the_pixel_aimed_at() {
        let area = |m: &Monitor| DesktopArea {
            left: m.x,
            top: m.y,
            width: m.width,
            height: m.height,
        };
        let monitor = |x, y, width, height| Monitor {
            id: String::new(),
            name: String::new(),
            x,
            y,
            width,
            height,
            primary: false,
            arranged: None,
        };
        let desk = [
            monitor(0, 0, 2560, 1440),
            monitor(2560, 360, 1920, 1080),
            monitor(-1280, -200, 1280, 1024),
        ];
        let whole = DesktopArea {
            left: -1280,
            top: -200,
            width: 1280 + 2560 + 1920,
            height: 1640,
        };
        let inside = |m: &Monitor, (x, y): (i32, i32)| {
            x >= m.x && x < m.x + m.width as i32 && y >= m.y && y < m.y + m.height as i32
        };
        // The viewer's own arithmetic (pace-viewer's `Placement::normalize`)
        // for a window showing the picture at `shown` pixels, its pointer on
        // the window pixel whose corner is nearest stream pixel `p`'s.
        let viewer = |p: u32, size: u32, shown: f32| {
            let at = (p as f32 * shown / size as f32).round();
            ((at / shown).clamp(0.0, 1.0) * 65535.0).round() as u16
        };
        for (i, m) in desk.iter().enumerate() {
            let screen = area(m);
            for shown in [m.width as f32, 1280.0, 3000.0] {
                let rows = [0, m.height / 2, m.height - 1];
                for py in rows {
                    for px in (0..m.width).step_by(7).chain([m.width - 1]) {
                        let shown_h = shown * m.height as f32 / m.width as f32;
                        let hit = pointer_to_desktop(
                            viewer(px, m.width, shown),
                            viewer(py, m.height, shown_h),
                            screen,
                        );
                        assert!(inside(m, hit), "monitor {i}: {hit:?} is off it");
                        for (j, other) in desk.iter().enumerate() {
                            assert!(j == i || !inside(other, hit), "monitor {i} hit {j}");
                        }
                        if shown == m.width as f32 {
                            assert_eq!(hit, (m.x + px as i32, m.y + py as i32));
                        }
                    }
                }
            }
            // The far corners are reachable and stay on the monitor.
            let far = pointer_to_desktop(65535, 65535, screen);
            assert_eq!(far, (m.x + m.width as i32 - 1, m.y + m.height as i32 - 1));
            assert_eq!(pointer_to_desktop(0, 0, screen), (m.x, m.y));
        }
        // The whole desktop as one picture: each monitor's pixels are where
        // the desktop has them.
        for m in &desk {
            for (dx, dy) in [(0, 0), (m.width - 1, m.height - 1), (m.width / 3, 5)] {
                let aimed = (m.x + dx as i32, m.y + dy as i32);
                let (x, y) = desktop_to_pointer(aimed.0, aimed.1, whole);
                assert_eq!(pointer_to_desktop(x, y, whole), aimed);
            }
        }
    }

    /// A viewer's screen, any size it says, never makes the encoder's
    /// picture larger than the screen captured, nor a side under 16: the
    /// encoders scale only down, and Windows' GPU encoders refuse less.
    #[test]
    fn a_fitted_picture_is_never_larger_than_its_source_nor_tiny() {
        assert_eq!(fit_within((1922, 1086), (1921, 1200)), (1904, 1080));
        let sources = [
            (1922, 1086),
            (1922, 1087),
            (1920, 1080),
            (2560, 1440),
            (1080, 1920),
            (3840, 2160),
            (1366, 768),
            (2420, 1668),
        ];
        for source in sources {
            for lw in (0..=4000).step_by(37).chain([1, 15, 16, 17, 1921]) {
                for lh in (0..=2400).step_by(29).chain([1, 7, 8, 15, 16, 1200]) {
                    let (w, h) = fit_within(source, (lw, lh));
                    assert!(
                        w <= source.0 && h <= source.1 && w >= 16 && h >= 16,
                        "{source:?} in {lw}x{lh} gave {w}x{h}"
                    );
                }
            }
        }
    }
}
