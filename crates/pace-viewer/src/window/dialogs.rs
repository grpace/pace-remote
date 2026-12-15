//! Small windows of their own, for before or after a session: an error,
//! an offer to say yes or no to.

use super::*;

/// Shows an error in a window of its own and waits for a key, for errors
/// before a session's window opened. Does nothing when no window can open:
/// the message has been printed.
/// With `for_ai`, C copies that text (Copy for AI).
pub fn show_error(title: &str, message: &str, for_ai: Option<&str>) {
    let body = sentence(
        message
            .strip_prefix("Couldn't connect: ")
            .unwrap_or(message),
    );
    let footer = match for_ai {
        Some(_) => format!(
            "Press C to copy it for an AI assistant or a bug report ({}), any other key to close.",
            pace_client::for_ai_words().label
        ),
        None => "Press any key to close.".to_owned(),
    };
    let _ = small_window(title, &body, &footer, false, for_ai);
}

/// The host's screen is open on as many devices as can have it: a small
/// window says who, and Enter disconnects them. True when the person
/// chose that.
pub fn show_offer(title: &str, body: &str, footer: &str) -> bool {
    small_window(title, body, footer, true, None)
}

/// A small window with a title, a sentence and a footer, waiting for a
/// key. With `offer`, Enter answers yes; any other key or closing, no.
/// With `for_ai`, C copies that text and the window stays: on X11 a copy
/// is gone with the program that holds it.
fn small_window(title: &str, body: &str, footer: &str, offer: bool, for_ai: Option<&str>) -> bool {
    let mut footer = footer.to_owned();
    let Ok(sdl) = sdl3::init() else {
        return false;
    };
    let Ok(video) = sdl.video() else {
        return false;
    };
    let Ok(window) = video
        .window(&format!("{title} - Pace Remote"), 600, 260)
        .position_centered()
        .resizable()
        .high_pixel_density()
        .build()
    else {
        return false;
    };
    let mut canvas = window.into_canvas();
    let renderer = canvas.raw();
    let Ok(mut pump) = sdl.event_pump() else {
        return false;
    };
    let font = Font::new();
    let mut cache = TextCache::default();
    let mut redraw = true;
    loop {
        for event in pump.poll_iter() {
            match event {
                Event::KeyDown {
                    keycode:
                        Some(sdl3::keyboard::Keycode::Return | sdl3::keyboard::Keycode::KpEnter),
                    repeat: false,
                    ..
                } if offer => return true,
                Event::KeyDown {
                    keycode: Some(sdl3::keyboard::Keycode::C),
                    repeat: false,
                    ..
                } if let Some(text) = for_ai => {
                    crate::clipboard::copy_here(text);
                    footer = format!(
                        "{}. Paste it, then press any other key to close.",
                        pace_client::for_ai_words().copied
                    );
                    redraw = true;
                }
                Event::Quit { .. }
                | Event::KeyDown { repeat: false, .. }
                | Event::MouseButtonDown { .. } => return false,
                Event::Window { .. } => redraw = true,
                _ => {}
            }
        }
        if redraw {
            redraw = false;
            let (out_w, out_h) = canvas.output_size().unwrap_or((600, 260));
            let (win_w, _) = canvas.window().size();
            canvas.set_draw_color(sdl3::pixels::Color::RGB(12, 13, 15));
            canvas.clear();
            let mut painter = Painter {
                renderer,
                font: &font,
                cache: &mut cache,
                scale: canvas
                    .window()
                    .display_scale()
                    .max(out_w as f32 / win_w.max(1) as f32)
                    .max(0.5),
                alpha: 1.0,
                dy: 0.0,
            };
            painter.panel((out_w as f32, out_h as f32), title, body, Some(&footer));
            cache.sweep();
            canvas.present();
        }
        // Nothing to do until a key, a click or the window says so.
        crate::wake::wait(Instant::now() + Duration::from_millis(500));
    }
}

/// On a Mac, puts the window in front of the others and gives it the
/// keyboard. Started by the desktop app from inside its bundle, the viewer
/// is counted as part of the app, and its window otherwise opens (and,
/// after SDL's raise, stays) behind every window already on the screen
/// (`shim/front_mac.m`). Elsewhere the window manager does this.
pub(super) fn to_front(window: &sdl3::video::Window) {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pace_window_to_front(window: *mut std::ffi::c_void);
        }
        // SAFETY: on the window's own thread, the main one; SDL's property
        // is the NSWindow it made for this window, alive while the window
        // is, and the shim only orders it and makes it key.
        unsafe {
            let props = sys::SDL_GetWindowProperties(window.raw());
            let ns = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                std::ptr::null_mut(),
            );
            if !ns.is_null() {
                pace_window_to_front(ns);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}
