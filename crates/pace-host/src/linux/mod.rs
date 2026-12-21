//! The Linux host's two display servers, chosen at run time: X11
//! (`crate::x11`) or Wayland through the desktop portal
//! (`crate::wayland`). Each type here forwards to one or the other, so the
//! session sees one capture, one injector and one pointer watcher, as on
//! every other platform.

mod audio_pipewire;
mod audio_pulse;
pub mod firewall;
mod focus;
pub mod wifi;

use crate::{
    platform::{
        DesktopArea, FocusWatcher, Grab, InputInjector, Piece, PointerAt, PointerPlace,
        PointerWatcher, Screen, ScreenCapture, SoundCapture, SystemClipboard,
    },
    system::{
        self,
        console::{ConsoleCapture, ConsolePointer, OwnerDesktop},
        remote::{RemoteClipboard, RemoteSound},
        typing::ConsoleInput,
    },
    wayland::{
        capture::WaylandCapture,
        cursor::WaylandPointer,
        direct::{self, DirectCapture, DirectPointer},
        input::WaylandInput,
        virtual_input::{self, VirtualInput},
    },
    x11::{
        capture::X11Capture,
        cursor::{CursorWatcher, X11Place},
        inject::X11Input,
    },
};
use pace_protocol::{control::Control, input::InputEvent};
use std::{sync::atomic::AtomicBool, time::Instant};

/// Waits until one of `fds` has something, or for exactly `wait` (a second
/// at most, as every caller looks around now and then). `poll` takes whole
/// milliseconds, which is a sixteenth of a frame past a frame's slot.
pub fn wait_any(fds: &mut [libc::pollfd], wait: std::time::Duration) {
    let wait = wait.min(std::time::Duration::from_secs(1));
    let wait = libc::timespec {
        tv_sec: wait.as_secs() as libc::time_t,
        tv_nsec: wait.subsec_nanos() as libc::c_long,
    };
    // SAFETY: valid pollfds with their number, a timespec that outlives the
    // call, and no change to the signals let in.
    unsafe {
        libc::ppoll(
            fds.as_mut_ptr(),
            fds.len() as libc::nfds_t,
            &wait,
            std::ptr::null(),
        )
    };
}

/// Which display server to share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Backend {
    X11,
    Wayland,
}

impl Screen {
    /// This screen for a picture of its own: on Wayland its input and
    /// pointer follow the session its own capture reads, never another
    /// picture's (a second screen's).
    pub fn for_picture(&self) -> Self {
        Self {
            lane: Default::default(),
            ..self.clone()
        }
    }

    /// The display server to share: the one asked for, else Wayland when
    /// this is a Wayland session and no X display was named, else X11.
    pub fn backend(&self) -> Backend {
        self.backend.unwrap_or_else(|| {
            let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
            if wayland && self.display.is_none() {
                Backend::Wayland
            } else {
                Backend::X11
            }
        })
    }
}

/// Whether the screen is the computer's own console, read and typed at
/// by the system service for a person's viewer.
fn at_console() -> bool {
    system::in_service()
}

pub enum Capture {
    X11(Box<X11Capture>),
    Wayland(Box<WaylandCapture>),
    /// A wlroots compositor, read directly.
    Direct(Box<DirectCapture>),
    /// The system service: whatever the monitor shows.
    Console(Box<ConsoleCapture>),
    /// The system service on a console it cannot read: the owner's
    /// desktop, through their helper.
    Owner(Box<OwnerDesktop>),
}

impl ScreenCapture for Capture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        if at_console() {
            return match ConsoleCapture::for_screen(screen) {
                Ok(console) => Ok(Self::Console(Box::new(console))),
                Err(why) => match OwnerDesktop::instead_of(&why) {
                    Some(owner) => Ok(Self::Owner(Box::new(owner?))),
                    None => Err(why),
                },
            };
        }
        if let Some((size, fps)) = crate::system::console::test_screen() {
            let console = ConsoleCapture::test(size, crate::system::console::TEST_FORMAT, fps)?;
            return Ok(Self::Console(Box::new(console)));
        }
        Ok(match screen.backend() {
            Backend::X11 => Self::X11(Box::new(X11Capture::for_screen(screen)?)),
            Backend::Wayland if direct::wanted() => {
                Self::Direct(Box::new(DirectCapture::for_screen(screen)?))
            }
            Backend::Wayland => Self::Wayland(Box::new(WaylandCapture::for_screen(screen)?)),
        })
    }

    fn describe(&self) -> String {
        match self {
            Self::X11(c) => c.describe(),
            Self::Wayland(c) => c.describe(),
            Self::Direct(c) => c.describe(),
            Self::Console(c) => c.describe(),
            Self::Owner(c) => c.describe(),
        }
    }

    fn width(&self) -> u32 {
        match self {
            Self::X11(c) => c.width(),
            Self::Wayland(c) => c.width(),
            Self::Direct(c) => c.width(),
            Self::Console(c) => c.width(),
            Self::Owner(c) => c.width(),
        }
    }

    fn height(&self) -> u32 {
        match self {
            Self::X11(c) => c.height(),
            Self::Wayland(c) => c.height(),
            Self::Direct(c) => c.height(),
            Self::Console(c) => c.height(),
            Self::Owner(c) => c.height(),
        }
    }

    fn area(&self) -> DesktopArea {
        match self {
            Self::X11(c) => c.area(),
            Self::Wayland(c) => c.area(),
            Self::Direct(c) => c.area(),
            Self::Console(c) => c.area(),
            Self::Owner(c) => c.area(),
        }
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        match self {
            Self::X11(c) => c.wait_for_change(deadline),
            Self::Wayland(c) => c.wait_for_change(deadline),
            Self::Direct(c) => c.wait_for_change(deadline),
            Self::Console(c) => c.wait_for_change(deadline),
            Self::Owner(c) => c.wait_for_change(deadline),
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        match self {
            Self::X11(c) => c.grab_all(),
            Self::Wayland(c) => c.grab_all(),
            Self::Direct(c) => c.grab_all(),
            Self::Console(c) => c.grab_all(),
            Self::Owner(c) => c.grab_all(),
        }
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        match self {
            Self::X11(c) => c.grab_changed(),
            Self::Wayland(c) => c.grab_changed(),
            Self::Direct(c) => c.grab_changed(),
            Self::Console(c) => c.grab_changed(),
            Self::Owner(c) => c.grab_changed(),
        }
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        match self {
            Self::X11(c) => c.pinnable_memory(),
            Self::Wayland(c) => c.pinnable_memory(),
            Self::Direct(c) => c.pinnable_memory(),
            Self::Console(c) => c.pinnable_memory(),
            Self::Owner(c) => c.pinnable_memory(),
        }
    }

    /// A Wayland screencast's DMA-BUFs, or the console's screens drawn on
    /// the GPU, for an encoder on that GPU; the others are read from
    /// system memory.
    fn link(&mut self) -> crate::encode::Link {
        match self {
            Self::Wayland(c) => c.link(),
            Self::Console(c) => c.link(),
            _ => crate::encode::Link::None,
        }
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        match self {
            Self::Wayland(c) => c.set_direct(direct),
            Self::Console(c) => c.set_direct(direct),
            _ => Ok(()),
        }
    }

    fn resized(&self) -> bool {
        match self {
            Self::X11(c) => c.resized(),
            Self::Wayland(c) => c.resized(),
            Self::Direct(c) => c.resized(),
            Self::Console(c) => c.resized(),
            Self::Owner(c) => c.resized(),
        }
    }

    fn retarget(&mut self) -> anyhow::Result<bool> {
        match self {
            Self::X11(c) => c.retarget(),
            // A portal's or the compositor's stream is of one monitor, and
            // the console's planes are read from the card per monitor: a
            // new monitor is a new stream, which `resize` opens.
            Self::Wayland(_) | Self::Direct(_) | Self::Console(_) | Self::Owner(_) => Ok(false),
        }
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        match self {
            Self::X11(c) => c.resize(),
            Self::Wayland(c) => c.resize(),
            Self::Direct(c) => c.resize(),
            Self::Console(c) => c.resize(),
            Self::Owner(c) => c.resize(),
        }
    }

    fn monitors(&self) -> crate::platform::Monitors {
        match self {
            Self::X11(c) => c.monitors(),
            Self::Wayland(c) => c.monitors(),
            Self::Direct(c) => c.monitors(),
            Self::Console(c) => c.monitors(),
            Self::Owner(c) => c.monitors(),
        }
    }

    fn someone_here(&mut self) -> bool {
        match self {
            Self::X11(c) => c.someone_here(),
            Self::Wayland(c) => c.someone_here(),
            Self::Direct(c) => c.someone_here(),
            Self::Console(c) => c.someone_here(),
            Self::Owner(c) => c.someone_here(),
        }
    }

    fn made_id(&self) -> Option<String> {
        match self {
            Self::X11(c) => c.made_id(),
            Self::Wayland(c) => c.made_id(),
            Self::Direct(c) => c.made_id(),
            // Made by the owner's helper, which keeps its name.
            Self::Console(_) | Self::Owner(_) => None,
        }
    }

    fn monitors_epoch(&self) -> u32 {
        match self {
            Self::X11(c) => c.monitors_epoch(),
            Self::Wayland(c) => c.monitors_epoch(),
            Self::Direct(c) => c.monitors_epoch(),
            Self::Console(c) => c.monitors_epoch(),
            Self::Owner(c) => c.monitors_epoch(),
        }
    }

    fn show(&mut self, wanted: &crate::platform::Shown) -> anyhow::Result<bool> {
        // A made screen is the owner's desktop's to make: the system
        // service hands over to it, where the owner is signed in.
        if *wanted == crate::platform::Shown::Fitted
            && let Self::Console(console) = self
        {
            match console.owner_desktop() {
                Ok(owner) => *self = Self::Owner(Box::new(owner)),
                Err(e) => tracing::warn!("no screen was made for the viewer: {e:#}"),
            }
        }
        match self {
            Self::X11(c) => c.show(wanted),
            Self::Wayland(c) => c.show(wanted),
            Self::Direct(c) => c.show(wanted),
            Self::Console(c) => c.show(wanted),
            Self::Owner(c) => c.show(wanted),
        }
    }

    fn pieces(&self) -> Vec<Piece> {
        match self {
            Self::X11(c) => c.pieces(),
            Self::Wayland(c) => c.pieces(),
            Self::Direct(c) => c.pieces(),
            Self::Console(c) => c.pieces(),
            Self::Owner(c) => c.pieces(),
        }
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        match self {
            Self::X11(c) => c.fit_within(limit),
            Self::Wayland(c) => c.fit_within(limit),
            Self::Direct(c) => c.fit_within(limit),
            Self::Console(c) => c.fit_within(limit),
            Self::Owner(c) => c.fit_within(limit),
        }
    }

    fn grabs_now(&self) -> bool {
        match self {
            Self::X11(c) => c.grabs_now(),
            Self::Direct(c) => c.grabs_now(),
            _ => false,
        }
    }

    fn arrived(&mut self) -> Option<std::time::Instant> {
        match self {
            Self::Direct(c) => c.arrived(),
            _ => None,
        }
    }

    fn pace(&mut self, fps: u32) {
        if let Self::Direct(c) = self {
            c.pace(fps);
        }
    }

    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        match self {
            Self::X11(c) => c.sized_for(limit),
            Self::Wayland(c) => c.sized_for(limit),
            Self::Direct(c) => c.sized_for(limit),
            Self::Console(c) => c.sized_for(limit),
            Self::Owner(c) => c.sized_for(limit),
        }
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        match self {
            Self::X11(c) => c.set_viewer(viewer),
            Self::Wayland(c) => c.set_viewer(viewer),
            Self::Direct(c) => c.set_viewer(viewer),
            Self::Console(c) => c.set_viewer(viewer),
            Self::Owner(c) => c.set_viewer(viewer),
        }
    }

    fn set_privacy(&mut self, on: bool) {
        // Blanking goes through the owner's desktop too.
        if on && let Self::Console(console) = self {
            match console.owner_desktop() {
                Ok(owner) => *self = Self::Owner(Box::new(owner)),
                Err(e) => tracing::warn!("the privacy screen stays off: {e:#}"),
            }
        }
        match self {
            Self::X11(c) => c.set_privacy(on),
            Self::Wayland(c) => c.set_privacy(on),
            Self::Direct(c) => c.set_privacy(on),
            Self::Console(c) => c.set_privacy(on),
            Self::Owner(c) => c.set_privacy(on),
        }
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        match self {
            Self::X11(c) => c.draw_pointer(on),
            Self::Wayland(c) => c.draw_pointer(on),
            Self::Direct(c) => c.draw_pointer(on),
            Self::Console(c) => c.draw_pointer(on),
            Self::Owner(c) => c.draw_pointer(on),
        }
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        // The owner's desktop does it, as it blanks for the privacy screen.
        if want.is_some()
            && let Self::Console(console) = self
        {
            match console.owner_desktop() {
                Ok(owner) => *self = Self::Owner(Box::new(owner)),
                Err(e) => tracing::warn!("One Screen stays off: {e:#}"),
            }
        }
        match self {
            Self::X11(c) => c.set_one_screen(want),
            Self::Wayland(c) => c.set_one_screen(want),
            Self::Direct(c) => c.set_one_screen(want),
            Self::Console(c) => c.set_one_screen(want),
            Self::Owner(c) => c.set_one_screen(want),
        }
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        match self {
            Self::X11(c) => c.set_join(how, soft, private),
            Self::Wayland(c) => c.set_join(how, soft, private),
            Self::Direct(c) => c.set_join(how, soft, private),
            Self::Console(c) => c.set_join(how, soft, private),
            Self::Owner(c) => c.set_join(how, soft, private),
        }
    }
}

pub enum Input {
    X11(Box<X11Input>),
    Wayland(WaylandInput),
    /// A wlroots compositor: a virtual keyboard and pointer.
    Virtual(Box<VirtualInput>),
    /// The system service: a keyboard and mouse of the kernel's.
    Console(Box<ConsoleInput>),
}

impl InputInjector for Input {
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        if at_console() {
            return Ok(Self::Console(Box::new(ConsoleInput::for_screen(
                screen, area,
            )?)));
        }
        Ok(match screen.backend() {
            Backend::X11 => Self::X11(Box::new(X11Input::for_screen(screen, area)?)),
            Backend::Wayland if virtual_input::wanted() => {
                Self::Virtual(Box::new(VirtualInput::for_screen(screen, area)?))
            }
            Backend::Wayland => Self::Wayland(WaylandInput::for_screen(screen, area)?),
        })
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        match self {
            Self::X11(i) => i.apply(event),
            Self::Wayland(i) => i.apply(event),
            Self::Virtual(i) => i.apply(event),
            Self::Console(i) => i.apply(event),
        }
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        match self {
            Self::X11(i) => i.flush(),
            Self::Wayland(i) => i.flush(),
            Self::Virtual(i) => i.flush(),
            Self::Console(i) => i.flush(),
        }
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        match self {
            Self::X11(i) => i.set_area(area, pieces),
            Self::Wayland(i) => i.set_area(area, pieces),
            Self::Virtual(i) => i.set_area(area, pieces),
            Self::Console(i) => i.set_area(area, pieces),
        }
    }

    fn release_all(&mut self) {
        match self {
            Self::X11(i) => i.release_all(),
            Self::Wayland(i) => i.release_all(),
            Self::Virtual(i) => i.release_all(),
            Self::Console(i) => i.release_all(),
        }
    }
}

pub enum Pointer {
    X11(Box<CursorWatcher>),
    Wayland(WaylandPointer),
    /// A wlroots compositor read directly: the pointer is in the picture.
    Direct(DirectPointer),
    /// The system service: the pointer the screen draws, and with it the
    /// word on which screen the viewer is looking at.
    Console(Box<ConsolePointer>),
}

impl PointerWatcher for Pointer {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        if at_console() {
            return Ok(Self::Console(Box::new(ConsolePointer::for_screen(screen)?)));
        }
        Ok(match screen.backend() {
            Backend::X11 => Self::X11(Box::new(CursorWatcher::for_screen(screen)?)),
            Backend::Wayland if direct::layout().is_some() => {
                Self::Direct(DirectPointer::for_screen(screen)?)
            }
            Backend::Wayland => Self::Wayland(WaylandPointer::for_screen(screen)?),
        })
    }

    fn watch(self, stop: &AtomicBool, send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        match self {
            Self::X11(w) => w.watch(stop, send),
            Self::Wayland(w) => w.watch(stop, send),
            Self::Direct(w) => w.watch(stop, send),
            Self::Console(w) => w.watch(stop, send),
        }
    }
}

/// Where the pointer is. An X server says. A Wayland compositor tells no
/// client, but says it to a portal stream, in its cursor metadata. The
/// system service reads it from the screen's pointer plane. Where neither
/// does (a wlroots compositor read directly, which draws the pointer into
/// the picture itself), viewers follow each other's pointer by where each
/// last put it.
pub enum Place {
    X11(Box<X11Place>),
    /// The sharing session the picture's capture reads says it.
    Portal(crate::wayland::sharing::Lane),
    Console,
}

impl PointerPlace for Place {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        if at_console() {
            return Ok(Self::Console);
        }
        Ok(match screen.backend() {
            Backend::X11 => Self::X11(Box::new(X11Place::for_screen(screen)?)),
            Backend::Wayland => Self::Portal(screen.lane.clone()),
        })
    }

    fn at(&mut self) -> Option<PointerAt> {
        match self {
            Self::X11(place) => place.at(),
            Self::Portal(lane) => {
                let session = lane.current()?;
                let said = *session.place.lock().unwrap_or_else(|e| e.into_inner());
                said.map(|at| match at {
                    Some((x, y)) => PointerAt::Desktop(x, y),
                    // On a monitor the picture does not show.
                    None => PointerAt::Picture(-1.0, -1.0),
                })
            }
            Self::Console => crate::platform::told::read(),
        }
    }
}

/// Where the keyboard's focus is: read from this session's desktop, or,
/// in the system service, by the owner's helper.
pub enum Focus {
    Local(Box<focus::AtSpiFocus>),
    Remote(crate::system::remote::RemoteFocus),
}

impl FocusWatcher for Focus {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if at_console() {
            Self::Remote(crate::system::remote::RemoteFocus::for_screen(screen)?)
        } else {
            Self::Local(Box::new(focus::AtSpiFocus::for_screen(screen)?))
        })
    }

    fn watch(
        self,
        stop: &AtomicBool,
        send: impl FnMut(crate::focus::Focused) -> bool,
    ) -> anyhow::Result<()> {
        match self {
            Self::Local(w) => w.watch(stop, send),
            Self::Remote(w) => w.watch(stop, send),
        }
    }
}

/// The clipboard: this session's own, or, in the system service, the
/// owner's through their helper.
pub enum Clipboard {
    Local(Box<pace_clipboard::x11::X11Clipboard>),
    /// A wlroots compositor's own clipboard (`wlr-data-control`).
    Wayland(Box<pace_clipboard::wlr::WlrClipboard>),
    /// GNOME's, through the portal session the capture holds.
    Portal(Box<crate::wayland::portal_clipboard::PortalClipboard>),
    Remote(RemoteClipboard),
}

impl SystemClipboard for Clipboard {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if system::in_service() {
            Self::Remote(RemoteClipboard::for_screen(screen)?)
        } else if screen.backend() == Backend::Wayland && crate::wayland::data_control_wanted() {
            Self::Wayland(Box::new(pace_clipboard::wlr::WlrClipboard::connect()?))
        } else if screen.backend() == Backend::Wayland && crate::wayland::portal_clipboard::wanted()
        {
            Self::Portal(Box::new(
                crate::wayland::portal_clipboard::PortalClipboard::for_screen(screen)?,
            ))
        } else {
            Self::Local(Box::new(pace_clipboard::x11::X11Clipboard::connect(
                screen.display.as_deref(),
            )?))
        })
    }
}

impl pace_clipboard::Board for Clipboard {
    fn wait_for_change(&mut self, timeout: std::time::Duration) -> anyhow::Result<bool> {
        match self {
            Self::Local(c) => c.wait_for_change(timeout),
            Self::Wayland(c) => c.wait_for_change(timeout),
            Self::Portal(c) => c.wait_for_change(timeout),
            Self::Remote(c) => c.wait_for_change(timeout),
        }
    }

    fn read(&mut self) -> anyhow::Result<pace_protocol::share::Clip> {
        match self {
            Self::Local(c) => c.read(),
            Self::Wayland(c) => c.read(),
            Self::Portal(c) => c.read(),
            Self::Remote(c) => c.read(),
        }
    }

    fn set(&mut self, clip: pace_protocol::share::Clip) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.set(clip),
            Self::Wayland(c) => c.set(clip),
            Self::Portal(c) => c.set(clip),
            Self::Remote(c) => c.set(clip),
        }
    }

    fn claim(&mut self, promised: std::sync::Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.claim(promised),
            Self::Wayland(c) => c.claim(promised),
            Self::Portal(c) => c.claim(promised),
            Self::Remote(c) => c.claim(promised),
        }
    }

    fn holds(&self, promised: &std::sync::Arc<pace_clipboard::Promised>) -> bool {
        match self {
            Self::Local(c) => c.holds(promised),
            Self::Wayland(c) => c.holds(promised),
            Self::Portal(c) => c.holds(promised),
            Self::Remote(c) => c.holds(promised),
        }
    }

    fn release(
        &mut self,
        promised: &std::sync::Arc<pace_clipboard::Promised>,
    ) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.release(promised),
            Self::Wayland(c) => c.release(promised),
            Self::Portal(c) => c.release(promised),
            Self::Remote(c) => c.release(promised),
        }
    }
}

/// What the speakers play: this session's own, or, in the system
/// service, the owner's through their helper.
pub enum Sound {
    PipeWire(Box<audio_pipewire::PipewireCapture>),
    Local(Box<audio_pulse::PulseCapture>),
    Remote(RemoteSound),
}

impl SoundCapture for Sound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        if system::in_service() {
            return Ok(Self::Remote(RemoteSound::open(source, frame_samples)?));
        }
        // Straight from PipeWire where it runs, which leaves GNOME's
        // microphone icon off; PulseAudio otherwise, and for a named source.
        match audio_pipewire::PipewireCapture::open(source, frame_samples) {
            Ok(sound) => Ok(Self::PipeWire(Box::new(sound))),
            Err(e) => {
                if source.is_none() {
                    tracing::debug!("reading the sound through PulseAudio: {e:#}");
                }
                Ok(Self::Local(Box::new(audio_pulse::PulseCapture::open(
                    source,
                    frame_samples,
                )?)))
            }
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::PipeWire(s) => s.describe(),
            Self::Local(s) => s.describe(),
            Self::Remote(s) => s.describe(),
        }
    }

    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<std::time::Duration>> {
        match self {
            Self::PipeWire(s) => s.read(out),
            Self::Local(s) => s.read(out),
            Self::Remote(s) => s.read(out),
        }
    }
}
