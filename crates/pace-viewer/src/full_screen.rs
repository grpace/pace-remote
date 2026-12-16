//! Full screen: the computer's picture alone on this display, as if one
//! were sitting at it (docs/using.md, "Full Screen"). The window keeps
//! the state here: the fade that settles the picture after the switch,
//! the pointer that hides when it rests, the hint said once on a device,
//! and which of this device's monitors the window opens and goes full
//! screen on.

use sdl3::{sys::everything as sys, video::Display};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// How long the pointer rests in full screen before it hides. Any
/// movement shows it again.
pub const POINTER_REST: Duration = Duration::from_secs(2);

/// The ground around the picture where its shape is not the window's:
/// the kit's picture ground, graphite 950 in either theme.
pub const GROUND: [u8; 4] = crate::kit::rgba(pace_brand::PICTURE_GROUND);

/// What full screen keeps between frames.
pub struct FullScreen {
    /// The picture settles in from the ground after a switch, so the
    /// moment the system resizes the window shows no stretched or torn
    /// picture. `None` once settled.
    fade_from: Option<Instant>,
    /// A switch happened before the first picture: it fades in when it
    /// arrives.
    fade_due: bool,
    /// When the pointer last moved over the window.
    pointer_moved: Instant,
    /// Whether this window hid the pointer.
    pub pointer_hidden: bool,
    /// Where the hint is remembered as said, on this device.
    hint_said: Option<PathBuf>,
}

impl FullScreen {
    pub fn new(data_dir: Option<PathBuf>) -> Self {
        // Movement follows the system's Reduce Motion, as everything
        // in the viewer does (`pace_viewer::motion`).
        pace_viewer::motion::watch(|| {});
        Self {
            fade_from: None,
            fade_due: false,
            pointer_moved: Instant::now(),
            pointer_hidden: false,
            hint_said: data_dir.map(|d| d.join("full-screen-hint-said")),
        }
    }

    /// The window went into or out of full screen: the picture settles
    /// in, now or with the first picture.
    pub fn switched(&mut self, pictured: bool) {
        if pictured {
            self.fade_from = Some(Instant::now());
        } else {
            self.fade_due = true;
        }
    }

    /// A picture was drawn: a fade waiting for one starts.
    pub fn pictured(&mut self) {
        if std::mem::take(&mut self.fade_due) {
            self.fade_from = Some(Instant::now());
        }
    }

    /// How much of the ground still covers the picture, 0 to 255, while
    /// it settles: the kit's arriving time on its curve, or its short
    /// fade with reduced motion. `None` once settled, so the window can
    /// stop drawing for it.
    pub fn cover(&mut self, now: Instant) -> Option<u8> {
        let from = self.fade_from?;
        let gone = now.saturating_duration_since(from).as_secs_f64();
        if gone >= pace_viewer::motion::seconds(pace_viewer::motion::Kind::Enter, true) as f64 {
            self.fade_from = None;
            return None;
        }
        let shown = pace_viewer::motion::arrived(gone);
        Some(((1.0 - shown) * 255.0).round() as u8)
    }

    /// The pointer moved over the window.
    pub fn pointer_moved(&mut self) {
        self.pointer_moved = Instant::now();
    }

    /// When a pointer resting since its last move is due to hide.
    pub fn hide_due(&self) -> Instant {
        self.pointer_moved + POINTER_REST
    }

    /// Whether the pointer should be hidden now: in full screen, with
    /// nothing to point at but the picture, after it rested a moment.
    pub fn hides_pointer(&self, full: bool, nothing_over: bool) -> bool {
        full && nothing_over && self.pointer_moved.elapsed() >= POINTER_REST
    }

    /// The hint's lines, the first time full screen is used on this
    /// device; `None` after that. Said once: the bar's Exit Full Screen
    /// and its key caps say it from then on.
    pub fn hint(&mut self, host: &str) -> Option<Vec<String>> {
        let path = self.hint_said.as_ref()?;
        if path.exists() {
            return None;
        }
        if let Err(e) = std::fs::write(path, b"") {
            tracing::debug!("cannot remember the full screen hint as said: {e}");
        }
        Some(vec![
            format!("Every key goes to {host} now."),
            "Ctrl+Alt+Shift+F leaves full screen. Rest the pointer on the top edge for the \
             Session Bar."
                .to_owned(),
        ])
    }
}

/// The display a session's window opens on: the one at `at`, a point in
/// the desktop's coordinates (the app passes its own window's middle),
/// else the one under the pointer, else the primary display. Wayland
/// says neither where a window is nor where the pointer is outside one:
/// there the desktop places it.
pub fn opening_display(video: &sdl3::VideoSubsystem, at: Option<(i32, i32)>) -> Option<Display> {
    let point = at.or_else(|| {
        if video.current_video_driver() == "wayland" {
            return None;
        }
        let (mut x, mut y) = (0.0f32, 0.0f32);
        // SAFETY: SDL's video is initialized (the caller holds it); the
        // call writes two floats.
        unsafe { sys::SDL_GetGlobalMouseState(&mut x, &mut y) };
        Some((x.round() as i32, y.round() as i32))
    });
    if let Some((x, y)) = point {
        let p = sys::SDL_Point { x, y };
        // SAFETY: a plain query with a point on the stack.
        let id = unsafe { sys::SDL_GetDisplayForPoint(&p) };
        if id != 0
            && let Some(found) = video
                .displays()
                .ok()
                .and_then(|all| all.into_iter().find(|d| d.to_ll() == id))
        {
            return Some(found);
        }
    }
    video.get_primary_display().ok()
}

/// What the host is told of a display: its size in physical pixels, the
/// most it shows at one stream pixel per screen pixel, its scale in
/// percent, and its refresh rate in Hz (0 when unknown).
pub fn display_facts(display: &Display) -> Option<([u32; 2], u32, u32)> {
    let mode = display.get_mode().ok()?;
    let density = if mode.pixel_density.is_finite() && mode.pixel_density > 0.0 {
        mode.pixel_density
    } else {
        1.0
    };
    let size = |v: i32| (v.max(1) as f32 * density).round() as u32;
    #[cfg(target_os = "macos")]
    let scale = crate::window::mac_display_scale(display.get_bounds().ok().map(|b| {
        (
            b.x() as f64 + b.width() as f64 / 2.0,
            b.y() as f64 + b.height() as f64 / 2.0,
        )
    }))
    .unwrap_or(1.0);
    // The system's own scale (Windows, X11, Wayland), times the pixels
    // behind each of its points.
    #[cfg(not(target_os = "macos"))]
    let scale = display
        .get_content_scale()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0)
        * density;
    let percent = (scale * 100.0).round().clamp(100.0, 400.0) as u32;
    let fps = if mode.refresh_rate.is_finite() && mode.refresh_rate >= 1.0 {
        mode.refresh_rate.round().clamp(1.0, 480.0) as u32
    } else {
        0
    };
    Some(([size(mode.w), size(mode.h)], percent, fps))
}

/// Moves the window to `display`: centered there, and in full screen
/// there when it was. Wayland places windows itself, so there a window
/// goes full screen on that display's output by asking for its desktop
/// mode, which changes nothing on the display.
pub fn move_to(window: &mut sdl3::video::Window, display: &Display, full: bool, wayland: bool) {
    let raw = window.raw();
    if wayland {
        // SAFETY: `raw` is the live window; the mode is SDL's own copy for
        // that display, read just before.
        unsafe {
            let mode = sys::SDL_GetDesktopDisplayMode(display.to_ll());
            if !mode.is_null() && sys::SDL_SetWindowFullscreenMode(raw, mode) {
                sys::SDL_SetWindowFullscreen(raw, true);
            }
        }
        return;
    }
    if full {
        let _ = window.set_fullscreen(false);
        // SAFETY: `raw` is the live window. Waits for the system to finish
        // leaving full screen (a Mac animates it) before moving on.
        unsafe { sys::SDL_SyncWindow(raw) };
    }
    if let Ok(bounds) = display
        .get_usable_bounds()
        .or_else(|_| display.get_bounds())
    {
        let (w, h) = window.size();
        let w = w.min(bounds.width()) as i32;
        let h = h.min(bounds.height()) as i32;
        let x = bounds.x() + (bounds.width() as i32 - w) / 2;
        let y = bounds.y() + (bounds.height() as i32 - h) / 2;
        window.set_position(
            sdl3::video::WindowPos::Positioned(x),
            sdl3::video::WindowPos::Positioned(y),
        );
    }
    if full {
        // SAFETY: as above: the move lands before full screen is asked for.
        unsafe { sys::SDL_SyncWindow(raw) };
        let _ = window.set_fullscreen(true);
    }
}

/// Wayland's full screen on a chosen output is SDL's exclusive mode at the
/// output's own mode. Leaving full screen there goes back to the desktop
/// kind, so the next one is on the window's own output.
pub fn forget_mode(window: &sdl3::video::Window) {
    // SAFETY: `raw` is the live window; NULL asks for the desktop kind.
    unsafe { sys::SDL_SetWindowFullscreenMode(window.raw(), std::ptr::null()) };
}

/// How far a Mac's menu bar comes down over the window in full screen, in
/// window units: on a display without a notch the menu bar slides over
/// the top of a full-screen window when the pointer reaches the top, so
/// the Session Bar opens under it. With a notch the system keeps the
/// window below the menu bar, and nothing is covered. 0 elsewhere.
pub fn menu_bar_cover(window: &sdl3::video::Window, full: bool) -> f32 {
    if !cfg!(target_os = "macos") || !full {
        return 0.0;
    }
    let Ok(display) = window.get_display() else {
        return 0.0;
    };
    let (Ok(bounds), usable) = (display.get_bounds(), display.get_usable_bounds()) else {
        return 0.0;
    };
    let (_, y) = window.position();
    if (y - bounds.y()).abs() > 1 {
        return 0.0;
    }
    // The menu bar's height as the desktop has it, or the usual 24 points
    // where it hides itself on that display.
    match usable {
        Ok(u) if u.y() > bounds.y() && u.y() - bounds.y() < 64 => (u.y() - bounds.y()) as f32,
        _ => 24.0,
    }
}
