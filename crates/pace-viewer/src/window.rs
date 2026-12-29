//! The viewer window: uploads each decoded picture to a texture, presents
//! it, and turns SDL input into protocol events. Runs on the main thread,
//! as SDL requires.

use crate::{
    ConnectArgs, Decoded, Handoff, TextureLayout as Layout, glass,
    overlay::{Action, Bar, BarLink, BarState, Opened, Painter, shortcut},
    present,
    stats::Stats,
    text::{Font, TextCache},
};
use anyhow::{Context, anyhow};
use pace_client::{
    CursorImage, EndKind, Moment, Session, SessionState, StreamInfo, monitors, says,
    touch::{TouchAction, TouchOutput, TouchPhase, TouchPoint},
};
use pace_measure::{CELL_H, CELL_W, Reading, TOGGLE_CELL};
use pace_protocol::{input::InputEvent, monitor::Shown, now_micros, text::sentence};
use pace_viewer::{
    audio::Audio,
    cursor::sized_cursor,
    decode::{ColorInfo, PresentDevice, VulkanDevice, VulkanPresenter},
    events::Event as Said,
    motion::{self, Kind, Tween},
    pipeline::Started,
};
use sdl3::{
    event::{Event, WindowEvent},
    keyboard::Mod,
    mouse::MouseButton,
    sys::everything as sys,
};
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

mod actions;
mod dialogs;
mod draw;
mod input;
mod last_picture;
mod link;
mod measure;
mod picture;
mod pointer;
mod scaler;
mod setup;
mod sizing;
mod status;
mod texture;

use dialogs::to_front;
pub use dialogs::{show_error, show_offer};
use draw::Look;
use measure::PendingClick;
use pointer::*;
use setup::stream_words;
use status::*;
#[cfg(windows)]
pub(crate) use texture::colorspace;
use texture::*;

/// Frames at the start of a session are left out of the statistics: the
/// first keyframe and cold caches are not what a session feels like.
const WARM_UP: Duration = Duration::from_millis(500);

/// The longest the window's loop sleeps with nothing due: what it only
/// polls (the clipboard, the session's lists, a pointer another device
/// moves) is seen within this.
const IDLE: Duration = Duration::from_millis(100);

/// Where the video sits inside a window of another shape.
#[derive(Clone, Copy)]
struct Placement {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Placement {
    /// Actual Size: a picture that stands for `full` pixels, one of those
    /// on one output pixel and centered where it fits, else as large as
    /// fits.
    fn actual(full: (f32, f32), output: (f32, f32)) -> Self {
        if full.0 <= output.0 && full.1 <= output.1 {
            let (w, h) = (full.0.round(), full.1.round());
            return Self {
                x: ((output.0 - w) / 2.0).floor(),
                y: ((output.1 - h) / 2.0).floor(),
                w,
                h,
            };
        }
        Self::fit(full, output)
    }

    fn fit(video: (f32, f32), output: (f32, f32)) -> Self {
        // The limiting side fills the output exactly; only the other one is
        // computed, so rounding never leaves a sliver along a full edge.
        let (w, h) = if output.0 * video.1 <= output.1 * video.0 {
            (output.0, video.1 * output.0 / video.0)
        } else {
            (video.0 * output.1 / video.1, output.1)
        };
        Self {
            x: (output.0 - w) / 2.0,
            y: (output.1 - h) / 2.0,
            w,
            h,
        }
    }

    /// A point in output pixels as a fraction of the video, 0 to 65535.
    /// Points on the bars around the video clamp to its edge.
    fn normalize(&self, x: f32, y: f32) -> (u16, u16) {
        let unit = |v: f32, start: f32, size: f32| {
            (((v - start) / size.max(1.0)).clamp(0.0, 1.0) * 65535.0).round() as u16
        };
        (unit(x, self.x, self.w), unit(y, self.y, self.h))
    }
}

/// The window size, in window units, for a stream of `video` pixels on a
/// screen with `usable` window units free, where each window unit covers
/// `density` physical pixels. One stream pixel per screen pixel when that
/// leaves room around the window; otherwise the largest size of the same
/// shape within nine tenths of the screen.
fn initial_window_size(video: (u32, u32), usable: (u32, u32), density: f32) -> (u32, u32) {
    // A host between monitors can name a picture of no size: never a
    // divisor of zero below.
    let video = (video.0.max(1), video.1.max(1));
    let density = if density.is_finite() && density > 0.0 {
        density
    } else {
        1.0
    };
    // The stream at one pixel per pixel, in window units.
    let exact = (
        (video.0 as f32 / density).round().max(1.0) as u32,
        (video.1 as f32 / density).round().max(1.0) as u32,
    );
    let limit = (usable.0 * 9 / 10, usable.1 * 9 / 10);
    if exact.0 <= limit.0 && exact.1 <= limit.1 {
        return exact;
    }
    // Compare the two scale factors as cross products, to stay in integers.
    if limit.0 as u64 * video.1 as u64 <= limit.1 as u64 * video.0 as u64 {
        (
            limit.0,
            (video.1 as u64 * limit.0 as u64 / video.0 as u64) as u32,
        )
    } else {
        (
            (video.0 as u64 * limit.1 as u64 / video.1 as u64) as u32,
            limit.1,
        )
    }
}

/// How the window ended, for the caller.
pub struct Outcome {
    pub stats: Stats,
    /// Why the session ended, when the host or the link ended it (the
    /// window has shown it already). `None` when the user closed it.
    pub ended: Option<String>,
    /// The session ended, and the person chose to open the computer
    /// again: `Some(true)` to disconnect the others as it joins,
    /// `Some(false)` to join them.
    pub again: Option<bool>,
}

/// Once for each computer, going full screen: a screen this display's size
/// when the computer's own would be scaled or framed by bars here, as a
/// notice with its button. Never for a guest.
fn fit_offer(
    window: &sdl3::video::Window,
    session: &Session,
    host_name: &str,
    args: &ConnectArgs,
) -> Option<Notice> {
    if args.guest.is_some() {
        return None;
    }
    let ([w, h], _, _) = crate::full_screen::display_facts(&window.get_display().ok()?)?;
    let offer = session.full_screen_offer(host_name.to_owned(), w, h)?;
    Notice::owned(vec![offer.text, offer.detail]).map(|n| Notice {
        action: Some((Action::AddScreenHere, offer.button)),
        ..n
    })
}

/// What to call the host on screen: the name it has in the fleet, which
/// is the one its owner chose, or else the name it reports for itself.
pub fn shown_name(info: &StreamInfo) -> &str {
    info.fleet_member.as_deref().unwrap_or(&info.host_name)
}

/// SDL, started once for the viewer's whole run, and the display its
/// window opens on: the app's window's (`--at`), or the pointer's. Started
/// before the session, so what the host is told of this display and the
/// window both come from the same start, and SDL is not started and
/// stopped again just to ask.
pub struct Opening {
    // Dropped in this order: the video before SDL itself.
    video: sdl3::VideoSubsystem,
    sdl: sdl3::Sdl,
    display: Option<sdl3::video::Display>,
}

impl Opening {
    /// Call on the main thread.
    pub fn new(at: Option<(i32, i32)>) -> anyhow::Result<Self> {
        // By default SDL lets Alt+Tab out of a grabbed full-screen window,
        // and minimizes it. A grab here means every key goes to the remote
        // machine; Ctrl+Alt+Shift+G is the way out.
        sdl3::hint::set("SDL_ALLOW_ALT_TAB_WHILE_GRABBED", "0");
        // The window belongs to the app's launcher entry
        // (pace-remote.desktop): its icon in the dock and its name when
        // GNOME asks whether it may take the keyboard's shortcuts, instead
        // of a gear and "pace-viewer".
        sdl3::hint::set("SDL_APP_ID", "pace-remote");
        // SDL drops a Mac trackpad's coasting unless told to keep it, and
        // a flick would then stop dead on the host when the fingers lift.
        #[cfg(target_os = "macos")]
        sdl3::hint::set("SDL_MAC_SCROLL_MOMENTUM", "1");
        // On Windows the title bar and taskbar take the icon embedded in
        // the program (`build.rs`) only when SDL is told its resource
        // number, and SDL's Direct3D 11 device must be multithread-capable
        // so the decoder thread can share it with the renderer
        // (`present_d3d11.c`, `ID3D10Multithread`).
        #[cfg(windows)]
        {
            sdl3::hint::set("SDL_WINDOWS_INTRESOURCE_ICON", "1");
            sdl3::hint::set("SDL_WINDOWS_INTRESOURCE_ICON_SMALL", "1");
            sdl3::hint::set("SDL_RENDER_DIRECT3D_THREADSAFE", "1");
        }
        let sdl = sdl3::init().map_err(|e| anyhow!("couldn't start SDL: {e}"))?;
        let video = sdl
            .video()
            .map_err(|e| anyhow!("no display available: {e}"))?;
        let display = crate::full_screen::opening_display(&video, at);
        Ok(Self {
            video,
            sdl,
            display,
        })
    }

    /// The display's size in physical pixels, the most this machine shows
    /// there at one stream pixel per screen pixel, its scale in percent,
    /// and its refresh rate in Hz. `None` when the display cannot be asked.
    pub fn facts(&self) -> Option<([u32; 2], u32, u32)> {
        self.display
            .as_ref()
            .and_then(crate::full_screen::display_facts)
    }
}

/// The session's window before the host has answered: made hidden while
/// it does, with its renderer, so that it is ready for the first picture
/// (it was made only after the host's welcome, and missed the first
/// keyframe). Shown, at the stream's size, by [`run`].
pub struct Shell {
    // Dropped in this order, as Vulkan needs: the presenter's pictures,
    // the renderer, its surface, the device, and SDL last.
    presenter: Option<VulkanPresenter>,
    canvas: sdl3::render::Canvas<sdl3::video::Window>,
    gpu_surface: Option<GpuSurface>,
    present_device: Option<PresentDevice>,
    /// Windows: the renderer's own Direct3D 11 device, for the decoder.
    renderer_device: Option<PresentDevice>,
    renderer_name: String,
    /// The rasterizer's name when the renderer is the CPU doing a GPU's
    /// work (`texture::software_rasterizer`).
    software: Option<String>,
    /// The room on the display, in window units; `None` when unknown.
    usable: Option<(u32, u32)>,
    /// Where windows may be placed: not on Wayland, which places them
    /// itself (one given a place there was sized for that display's scale
    /// and drawn stretched on another).
    bounds: Option<sdl3::rect::Rect>,
    opening: Opening,
}

impl Shell {
    /// Opens the window, hidden. `device` is the decoder's: where it can
    /// also draw, the renderer is made on it (`decode::VulkanPresenter`), so
    /// pictures reach the screen without leaving the GPU. Not while the
    /// beacon is read off the picture, which needs it in system memory.
    pub fn open(
        args: &ConnectArgs,
        opening: Opening,
        device: Option<PresentDevice>,
    ) -> anyhow::Result<Self> {
        let video = &opening.video;
        let placed = video.current_video_driver() != "wayland";
        let room = opening
            .display
            .as_ref()
            .and_then(|d| d.get_usable_bounds().or_else(|_| d.get_bounds()).ok());
        let usable = room.map(|bounds| (bounds.width(), bounds.height()));
        let bounds = room.filter(|_| placed);
        // Until the host says how large its picture is: the display's.
        let (width, height) = args
            .window
            .or_else(|| usable.map(|u| initial_window_size(u, u, 1.0)))
            .unwrap_or((1280, 720));
        let open_window = |vulkan: bool| -> anyhow::Result<sdl3::video::Window> {
            let mut builder = video.window("Pace Remote", width.max(1), height.max(1));
            match centered(bounds, width.max(1), height.max(1)) {
                Some((x, y)) => builder.position(x, y),
                None => builder.position_centered(),
            };
            builder
                .hidden()
                .resizable()
                // Ask for every physical pixel. Without this, a display
                // that packs two pixels into each window unit hands us a
                // half-resolution surface and stretches it, which blurs
                // the stream.
                .high_pixel_density();
            if vulkan {
                builder.vulkan();
            }
            let mut window = builder.build().context("couldn't open a window")?;
            // Never narrower than the Session Bar at its usual widest, so
            // no button of it is cut off at the window's edge.
            let (w, h) = crate::session_bar::NARROWEST;
            if let Err(e) = window.set_minimum_size(w, h) {
                tracing::debug!("the window's smallest size wasn't set: {e}");
            }
            Ok(window)
        };
        let shared = device
            .as_ref()
            .filter(|_| args.present == crate::Present::Auto && !args.beacon)
            .and_then(|device| Some((device, device.vulkan()?)));
        let (mut gpu_surface, mut presenter, mut canvas) = (None, None, None);
        if let Some((device, vulkan)) = shared {
            let window = open_window(true)?;
            let made = vulkan_renderer(window.raw(), &vulkan)
                .and_then(|made| Ok((made, VulkanPresenter::new(device)?)));
            match made {
                Ok(((renderer, surface), ready)) => {
                    gpu_surface = Some(GpuSurface {
                        instance: vulkan.instance,
                        surface,
                    });
                    presenter = Some(ready);
                    // SAFETY: `renderer` was just made for this window.
                    canvas = Some(unsafe {
                        sdl3::render::Canvas::from_window_and_renderer(window, renderer)
                    });
                }
                // Another window, since this one was made for Vulkan.
                Err(e) => tracing::info!(
                    "pictures will be copied through system memory: the decoder's GPU \
                     device cannot draw this window ({e:#})"
                ),
            }
        }
        let canvas = match canvas {
            Some(canvas) => canvas,
            None => open_window(false)?.into_canvas(),
        };
        // A Mac hands its touches only to a recognizer of the window's own.
        #[cfg(target_os = "macos")]
        crate::touchscreen::mac::watch(canvas.window());
        let renderer = canvas.raw();
        // SAFETY: `renderer` is the canvas's live renderer.
        unsafe { sys::SDL_SetRenderVSync(renderer, args.vsync as i32) };
        // SAFETY: as above; SDL returns a static or renderer-owned string.
        let renderer_name = unsafe {
            let name = sys::SDL_GetRendererName(renderer);
            if name.is_null() {
                "unknown".into()
            } else {
                std::ffi::CStr::from_ptr(name)
                    .to_string_lossy()
                    .into_owned()
            }
        };
        let renderer_device = present::renderer_device(renderer, &renderer_name);
        let software = software_rasterizer(renderer, &renderer_name);
        Ok(Self {
            presenter,
            canvas,
            gpu_surface,
            present_device: device,
            renderer_device,
            renderer_name,
            software,
            usable,
            bounds,
            opening,
        })
    }

    /// The renderer's own GPU device, where the decoder can work on it
    /// (Direct3D 11 on Windows), so it is probed there.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn renderer_device(&self) -> Option<&PresentDevice> {
        self.renderer_device.as_ref()
    }

    /// Names the window for the host, sizes it for its picture and shows
    /// it, on the display it was opened on.
    /// `stands`: the size the picture stands for, the host's screen when
    /// it is sent smaller (`pace_client::monitors::stands_for`).
    /// Returns the size it asked for, in window units.
    fn show(&mut self, args: &ConnectArgs, info: &StreamInfo, stands: (u32, u32)) -> (u32, u32) {
        let usable = self.usable.unwrap_or((info.width, info.height));
        let bounds = self.bounds;
        let window = self.canvas.window_mut();
        let _ = window.set_title(&format!("{} - Pace Remote", shown_name(info)));
        // At the stream's own size when it fits, and otherwise as large as
        // fits comfortably on the screen, keeping the stream's shape: a
        // window bigger than the screen would hide the local desktop. How
        // many physical pixels one window unit covers decides the size in
        // window units, so one stream pixel lands on one screen pixel.
        let place = |window: &mut sdl3::video::Window, density: f32| {
            let (w, h) = args
                .window
                .unwrap_or_else(|| initial_window_size(stands, usable, density));
            let _ = window.set_size(w.max(1), h.max(1));
            match centered(bounds, w.max(1), h.max(1)) {
                Some((x, y)) => window.set_position(
                    sdl3::video::WindowPos::Positioned(x),
                    sdl3::video::WindowPos::Positioned(y),
                ),
                None => window.set_position(
                    sdl3::video::WindowPos::Centered,
                    sdl3::video::WindowPos::Centered,
                ),
            };
            (w.max(1), h.max(1))
        };
        let density = window.pixel_density();
        let mut asked = place(window, density);
        window.show();
        // Some systems say a window's density only once it is shown: if it
        // is not what the size was picked for, the size was in the wrong
        // unit.
        let shown = window.pixel_density();
        if args.window.is_none() && (shown - density).abs() > 0.01 {
            asked = place(window, shown);
        }
        to_front(window);
        asked
    }
}

/// A window of `w` by `h` centered in `bounds`, where windows are placed.
fn centered(bounds: Option<sdl3::rect::Rect>, w: u32, h: u32) -> Option<(i32, i32)> {
    bounds.map(|b| {
        (
            b.x() + (b.width() as i32 - w as i32) / 2,
            b.y() + (b.height() as i32 - h as i32) / 2,
        )
    })
}

/// One pass of the window's loop: the sizes it began with, and what
/// follows from them. Taken before the pass reads its input and used for
/// all of it, so a resize read in this pass shows in the next.
#[derive(Clone, Copy)]
struct Pass {
    /// The drawable's size, in physical pixels.
    out: (u32, u32),
    /// The window's size, in window units.
    win: (u32, u32),
    /// Where the picture sits in the drawable.
    placement: Placement,
    /// Physical pixels to a window unit, across and down. Mouse positions
    /// arrive in window coordinates, which differ from output pixels on
    /// high-density displays.
    density: (f32, f32),
    /// Input reaches the host only while the link is known to be up, and
    /// a picture shows what it does.
    live: bool,
    /// The scale the window's own controls are drawn at.
    ui_scale: f32,
}

/// The session's window while it runs: what its loop keeps from one pass
/// to the next. Each job has its own module: `input` (SDL's events),
/// `actions` (what the bar and the shortcuts ask), `link` (the session's
/// word and the host's state), `picture` (the decoder's pictures onto
/// textures), `sizing`, `draw` (the picture and what goes over it) and
/// `measure` (statistics and the probe).
///
/// Fields are dropped in the order they are declared, which is the order
/// Vulkan needs when an error ends the window early: what was made on the
/// renderer, the presenter's pictures, the renderer, its surface, the
/// devices, and SDL last. [`View::finish`] drops them in the same order.
struct View<'a> {
    args: &'a ConnectArgs,
    info: &'a StreamInfo,
    handoff: &'a Handoff,
    session: &'a std::sync::Arc<Session>,
    audio: &'a mut Audio,
    events: &'a std::sync::mpsc::Receiver<Said>,

    text_cache: TextCache,
    /// The host's pointer drawn on the picture, for when another device
    /// moves it: its texture, made from the shape the host last sent.
    pointer_sprite: Option<PointerSprite>,
    /// The uploaded picture, when it came through system memory.
    texture: Option<VideoTexture>,
    /// The cursor in use must stay alive for as long as SDL shows it.
    remote_cursor: Option<sdl3::mouse::Cursor>,
    /// The picture at another size than the stream's, through the sharp
    /// scaler: what it draws with, made on the renderer.
    scaling: scaler::Scaling,
    /// Counts the pictures the presenter took, so a scaled one is made
    /// again only for a new picture or a new size.
    picture_serial: u64,
    /// The presenter's pictures as textures.
    gpu_textures: Option<GpuTextures>,
    presenter: Option<VulkanPresenter>,
    /// Elsewhere the window's own renderer draws pictures from the GPU
    /// (`present.rs`): Metal on a Mac, Direct3D 11 on Windows.
    direct: Option<Box<dyn present::Direct>>,
    canvas: sdl3::render::Canvas<sdl3::video::Window>,
    gpu_surface: Option<GpuSurface>,
    present_device: Option<PresentDevice>,
    renderer_device: Option<PresentDevice>,
    renderer: *mut sys::SDL_Renderer,
    /// The renderer is a software rasterizer: a picture drawn pixel for
    /// pixel is then sampled without filtering (`VideoTexture::filter`),
    /// which costs it a third of the CPU (docs/performance.md, "Findings").
    software: bool,

    /// Which of the presenter's two textures holds the picture to draw
    /// (the uploaded `texture` when `None`).
    gpu_shown: Option<usize>,
    /// Whether the picture to draw is the one `direct` holds.
    direct_shown: bool,
    /// The computer's last picture, for its card (`last_picture`).
    taking: last_picture::Taking,
    /// How the last picture reached the screen, said in the log when it
    /// changes and in Statistics.
    drawn: Option<Drawn>,
    /// The GPU device under the renderer was replaced: its textures are
    /// gone.
    device_reset: bool,
    /// Testing only: the picture this many GPU pictures from now is
    /// refused, to see the fall back to copying.
    fail_after: Option<u32>,
    font: Font,

    /// The room on the display, in window units.
    usable: (u32, u32),
    wayland: bool,
    /// Without an event type of its own to be woken with, the loop looks
    /// every millisecond, as it did before it could sleep.
    spin: bool,
    /// When the loop next has something to do of its own accord, as the
    /// last pass found; it sleeps until then unless woken.
    due: Option<Instant>,
    /// The drawable's size at the last pass: a resize is read as an event
    /// after this pass placed the picture, so the pass after it redraws at
    /// the new size (an idle host sends no frame that would).
    sized: (u32, u32),
    redraw: bool,

    stats: Stats,
    /// When pictures reach the screen, for the report: what the system's
    /// compositor says of each (a Mac, drawing with Metal).
    watching_glass: bool,
    on_glass: Vec<(u64, Option<u64>)>,
    /// Of `--simulate-redial-at`, how many have been made.
    redials: usize,
    started: Instant,
    last_log: Instant,
    last_click: Instant,
    pending_click: Option<PendingClick>,
    last_toggle: Option<bool>,
    /// The picture's size when the beacon was last read (`measure`).
    beacon_size: usize,
    last_timecode: Option<u32>,
    /// `$PACE_VIEW_FRAME_TRACE` names a file that gets a line for each
    /// picture shown, stage by stage, for measuring: which stage a late
    /// picture was late in. Off, it costs one branch a picture.
    frame_trace: Option<std::io::BufWriter<std::fs::File>>,

    /// The pointer image as the host sent it, and the scale it is shown at.
    cursor_image: Option<CursorImage>,
    cursor_scale: f32,
    /// The stream's size as decoded. It starts as what the host announced
    /// and follows the pictures themselves, so a resolution change on the
    /// host needs nothing else to keep the layout and the pointer right.
    video_size: (u32, u32),
    /// The full-size picture the window was last sized for. A picture the
    /// host made smaller for a slow network is drawn scaled up into the
    /// same window, so the window never shrinks under the person; only a
    /// new full size (the host's screen changed, another monitor) moves it.
    window_for: (u32, u32),

    /// The fleet's name for the computer, or the one the app passed.
    host_name: String,
    /// For the Statistics panel: what the host sends and what it encodes
    /// with. Both can differ after a reconnect: a host whose encoder
    /// stopped closes the connection so that the next one gets another.
    codec: String,
    encoder: String,
    /// The host's monitors and the one shown, from hosts that list them,
    /// looked at again a few times a second.
    monitor_list: Option<pace_protocol::monitor::Monitors>,
    monitors_read: Instant,
    link: Link,
    quiet: bool,
    /// Whether this connection has shown a picture, since when it has been
    /// up, and what the host said about the picture it is not sending.
    pictured: bool,
    connected_at: Instant,
    host_no_picture: Option<pace_protocol::control::NoPicture>,
    /// The link is up and shows no picture: what the panel says
    /// (`Session::no_picture`).
    blank: Option<pace_client::NoPicturePanel>,
    /// What the app that started the viewer was last told (`report`).
    reported: crate::report::Reported,
    /// The session ended and the person chose to open the computer again
    /// (`Outcome::again`).
    again: Option<bool>,
    host_rate: HostRate,
    /// How the session goes, read once a second, for the Meter and
    /// Statistics; and the presets as each reads on this device.
    measured: Measured,
    presets: Vec<pace_client::PresetInfo>,
    /// The picture's state while it is less than it could be
    /// (`Session::picture_state`), until when its label shows as it
    /// begins, where its chip was last drawn, and whether the pointer is
    /// on it (its words show then).
    picture_state: Option<pace_client::PictureState>,
    state_cue_until: Option<Instant>,
    /// When Copy for AI was pressed, while it still reads Copied.
    copied_at: Option<Instant>,
    state_chip: Option<crate::overlay::Rect>,
    over_state_chip: bool,
    /// The other devices that have this computer open, as last read.
    here: Vec<pace_client::OtherDevice>,
    /// Those devices as the More menu's Here Now lists them, a line each.
    here_lines: Vec<String>,
    /// What the host last said of its own work, read once a second.
    host_read: Instant,
    recent: Recent,

    held: Held,
    touchscreen: crate::touchscreen::Touchscreen,
    touch_sized: (u32, u32, f32),
    fullscreen: bool,
    keyboard_grab: bool,
    /// Fit to Window or Actual Size, as chosen for this computer (`None`:
    /// the window is filled), read once it answered; and whether the
    /// picture was last drawn larger than its pixels to fill the window.
    /// The window's size as this window last asked for it, and whether the
    /// person gave it another since: then it keeps theirs.
    asked_size: Option<(u32, u32)>,
    /// Reconnect Now was pressed on the Waiting banner, at this time.
    quiet_retry: Option<Instant>,
    sized_by_person: bool,
    size_choice: Option<pace_client::monitors::PictureSize>,
    size_read: bool,
    filled: bool,
    relative: bool,
    /// Relative motion not yet sent: the wire carries whole pixels.
    motion_rest: (f32, f32),
    /// Scroll not yet sent: the wire carries whole 1/120ths of a notch.
    wheel_rest: (f32, f32),
    /// A Ctrl+Alt+Shift click is choosing a monitor: its release stays here.
    picking: bool,
    pointer: Pointer,
    /// Where the host's pointer was last drawn, and whether this viewer
    /// has asked the host to follow its own.
    pointer_shown: Option<(f64, f64)>,
    pointer_followed: bool,
    /// What controllers asked of the window, gathered each pass.
    asks: Vec<pace_viewer::gamepad::Ask>,
    actions: Vec<Action>,

    bar: Bar,
    not_live: crate::session_bar::NotLive,
    banner: crate::session_bar::Banner,
    notice: Option<Notice>,
    /// The full-screen offer waits for the hint to end; asked for then, and
    /// so counted as made, only while still in full screen.
    offer_due: bool,
    /// Where the notice and its button were last drawn, whether it holds
    /// a press, and the finger that pressed it, until it lifts.
    notice_at: Option<crate::overlay::NoticeAt>,
    notice_pressed: bool,
    notice_finger: Option<u64>,
    /// The question before making a screen the main one, and where its
    /// buttons were last drawn, Cancel then the action.
    asking: Option<monitors::MainConfirm>,
    asking_buttons: Option<(crate::overlay::Rect, crate::overlay::Rect)>,
    overlay_drawn: Instant,
    /// What moves over the picture (brand/README.md, "Motion"): the
    /// Session Bar, the reconnecting banner and the not-live panel arriving
    /// and leaving, and the first picture fading in from the window's
    /// ground. Each asks for frames only while it moves.
    bar_in: Tween,
    banner_in: Tween,
    panel_in: Tween,
    picture_in: Tween,
    /// The banner's words as last drawn, for its fade once it is not needed.
    last_banner: Option<(String, String)>,
    motion_drawn: Instant,

    full: crate::full_screen::FullScreen,
    /// When `session.no_picture` was last polled while live and pictured.
    no_picture_read: Instant,
    /// The display the host was last told of, in `Hello` or since: the
    /// window moving to another is told, so a screen made for this device
    /// and the most the host sends follow it.
    told_display: Option<([u32; 2], u32, u32)>,
    display_moved: bool,
    /// The window's display refreshes every this many nanoseconds; 0 when
    /// it does not say.
    refresh_ns: i64,
    /// Pictures are paced to the refresh (`pace_client::Pacer`): the
    /// window waits for it (`--vsync`) and the preset favors motion.
    paced: bool,
    /// When the last new picture was presented, for the time between them.
    last_presented_us: Option<u64>,
    /// Back to Pace Remote was chosen: the app takes the session.
    docked: bool,
    sharing: crate::share::Sharing,
    /// Files dragged out of the picture, onto this device.
    drag_out: pace_viewer::drag::DragOut,
    drag_surface: Option<pace_viewer::drag::Surface>,

    // SDL's own, dropped after everything made with it, in the order the
    // window's setup left them before (the reverse of how they were made).
    /// Other threads wake the loop from here on (`crate::wake`). Held
    /// only to be dropped in its place, as is the display.
    _armed: Option<crate::wake::Armed>,
    pump: sdl3::EventPump,
    /// Game controllers, unless turned off (`crate::gamepad`).
    gamepads: Option<pace_viewer::gamepad::Gamepads>,
    mouse: sdl3::mouse::MouseUtil,
    _display: Option<sdl3::video::Display>,
    video: sdl3::VideoSubsystem,
    sdl: sdl3::Sdl,
}

#[allow(clippy::too_many_arguments)]
pub fn run(
    shell: Shell,
    args: &ConnectArgs,
    info: &StreamInfo,
    stream: &Started,
    handoff: &Handoff,
    session: &std::sync::Arc<Session>,
    audio: &mut Audio,
    events: &std::sync::mpsc::Receiver<Said>,
) -> anyhow::Result<Outcome> {
    let mut view = View::new(shell, args, info, stream, handoff, session, audio, events)?;
    'session: loop {
        if let Some(at) = view.due.take() {
            crate::wake::wait(at);
        }
        crate::wake::seen();
        let pass = view.begin();
        // Keys, the mouse, touches and the window's own events.
        while let Some(event) = view.pump.poll_event() {
            if view.on_event(event, &pass).is_break() {
                break 'session;
            }
        }
        view.after_input(&pass);
        // What the app and the microphone ask, then what the bar, the
        // shortcuts and the controllers asked for.
        if view.outside().is_break() || view.act(&pass).is_break() {
            break 'session;
        }
        view.follow_display();
        view.hide_pointer(&pass);
        // The session's word, and what is polled of it.
        if view.hear().is_break() {
            break 'session;
        }
        view.poll(&pass);
        view.check_link();
        view.wear_cursor(&pass);
        view.probe_click();
        // The newest picture, onto a texture or held on the GPU.
        let frame = view.take_frame();
        view.follow_size(frame.as_ref());
        let (frame, on_gpu) = view.upload(frame)?;
        view.follow_remote_pointer(&pass);
        // What is drawn, and drawing it.
        let look = view.look(&pass);
        if view.redraw {
            view.draw(&pass, &look, frame.as_ref());
        }
        view.account(frame, on_gpu, look.now);
        view.keep_picture(look.now);
        view.log_now_and_then();
        if view.scripted().is_break() {
            break;
        }
        // What this loop next does of its own accord. Until then it
        // sleeps: input, a decoded picture, the session's word and the
        // app's wake it at once (`crate::wake`), and what it only polls
        // (the clipboard, the session's lists) waits at most `IDLE`.
        if !view.spin {
            view.due = Some(view.next_due(&look));
        }
    }
    Ok(view.finish())
}

impl View<'_> {
    /// When the loop next has something to do: the soonest of what is
    /// due, `IDLE` at the latest, and now when a drawing is owed.
    fn next_due(&self, look: &Look) -> Instant {
        let now = Instant::now();
        let mut next = now + IDLE;
        let mut by = |at: Instant| next = next.min(at);
        // Something moving is drawn about every frame of a fast
        // display, and what is over the picture a few times a second.
        if look.moving || look.settling.is_some() {
            by(self.motion_drawn + Duration::from_millis(8));
        }
        // Not for what is over it and needs no clock: its last drawing is
        // long past on a still screen, and the loop would never sleep.
        if look.clocked {
            by(self.overlay_drawn + look.every);
        }
        if let Some(n) = &self.notice {
            by(n.until);
            by(n.until + look.leave);
        }
        if let Some(at) = self.touchscreen.next_due() {
            by(at);
        }
        if let Some(since) = self.pointer.on_edge_since {
            by(since + HOT_EDGE_DWELL);
        }
        if let Some(at) = self.gamepads.as_ref().and_then(|g| g.next_due()) {
            by(at);
        }
        if self.fullscreen && !self.full.pointer_hidden {
            by(self.full.hide_due());
        }
        // Another device's pointer on the picture is followed as it
        // moves, which nothing announces.
        if self.pointer_shown.is_some() {
            by(now + Duration::from_millis(16));
        }
        by(self.monitors_read + Duration::from_millis(250));
        by(self.last_log + Duration::from_secs(2));
        if matches!(self.link, Link::Up) {
            by(self.host_read + Duration::from_secs(1));
            if !self.quiet {
                let silent = Duration::from_millis(self.session.silent_ms());
                by(now + pace_client::QUIET_AFTER.saturating_sub(silent));
            }
            if !self.pictured {
                by(self.connected_at + NO_PICTURE);
            }
        }
        if let Some(every) = self.args.click_every_ms
            && self.last_toggle.is_some()
        {
            by(self.last_click + Duration::from_millis(every));
        }
        let started = self.started;
        let at_second = |s: f32| Duration::try_from_secs_f32(s).ok().map(|s| started + s);
        if let Some(at) = self.args.duration.and_then(at_second) {
            by(at);
        }
        if let Some(at) = self
            .args
            .simulate_redial_at
            .get(self.redials)
            .and_then(|&s| at_second(s))
        {
            by(at);
        }
        // A picture waiting for its refresh is drawn half a refresh ahead
        // of it.
        if let Some(due) = self.handoff.next_due_ns() {
            let wait = due - self.pace_lead_ns() - crate::pacing_ns();
            by(now + Duration::from_nanos(wait.max(0) as u64));
        }
        if self.redraw { now } else { next }
    }
}

/// A Mac display's scale: the pixels behind each of its points (2 on a
/// Retina display), for the display at `at` (a point in the desktop's
/// coordinates, which a Mac's and SDL's share), else the main one. SDL
/// gives a Mac's display mode in pixels with a density of 1, so the
/// system is asked.
#[cfg(target_os = "macos")]
pub fn mac_display_scale(at: Option<(f64, f64)>) -> Option<f32> {
    use std::ffi::c_void;
    #[repr(C)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetDisplaysWithPoint(
            point: CGPoint,
            max: u32,
            displays: *mut u32,
            count: *mut u32,
        ) -> i32;
        fn CGDisplayCopyDisplayMode(display: u32) -> *mut c_void;
        fn CGDisplayModeGetPixelWidth(mode: *mut c_void) -> usize;
        fn CGDisplayModeGetWidth(mode: *mut c_void) -> usize;
        fn CGDisplayModeRelease(mode: *mut c_void);
    }
    // SAFETY: plain queries of a display, which is there for as long as
    // the program has a window server; the one ID asked for is written to
    // a local, and the mode copied is checked for null and released once.
    unsafe {
        let mut display = CGMainDisplayID();
        if let Some((x, y)) = at {
            let (mut found, mut count) = (0u32, 0u32);
            if CGGetDisplaysWithPoint(CGPoint { x, y }, 1, &mut found, &mut count) == 0
                && count == 1
            {
                display = found;
            }
        }
        let mode = CGDisplayCopyDisplayMode(display);
        if mode.is_null() {
            return None;
        }
        let (pixels, points) = (
            CGDisplayModeGetPixelWidth(mode),
            CGDisplayModeGetWidth(mode),
        );
        CGDisplayModeRelease(mode);
        (points > 0).then(|| pixels as f32 / points as f32)
    }
}
