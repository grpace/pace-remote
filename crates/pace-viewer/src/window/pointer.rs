//! The pointer and the keys: the host's cursor drawn here, what is held
//! down, and touches turned into the computer's input.

use super::*;

/// Makes an SDL cursor from `image` shown at `scale` window units per host
/// pixel. On a display with `density` pixels per window unit, the image at
/// that many pixels goes with it, so the pointer is drawn sharp, not
/// stretched from the smaller image.
pub(super) fn make_cursor(
    image: &CursorImage,
    scale: f32,
    density: f32,
) -> Result<sdl3::mouse::Cursor, String> {
    let mut sized = sized_cursor(image, scale);
    let (w, h) = (sized.width as u32, sized.height as u32);
    let surface = sdl3::surface::Surface::from_data(
        &mut sized.rgba,
        w,
        h,
        w * 4,
        sdl3::pixels::PixelFormat::RGBA32,
    )
    .map_err(|e| e.to_string())?;
    // Declared here so it outlives the cursor's creation, which copies it.
    let mut dense = sized_cursor(image, scale * density);
    if density > 1.05 {
        let (dw, dh) = (dense.width as u32, dense.height as u32);
        let alternate = sdl3::surface::Surface::from_data(
            &mut dense.rgba,
            dw,
            dh,
            dw * 4,
            sdl3::pixels::PixelFormat::RGBA32,
        )
        .map_err(|e| e.to_string())?;
        // SAFETY: both surfaces are live; SDL takes its own reference to
        // the alternate image.
        if !unsafe { sys::SDL_AddSurfaceAlternateImage(surface.raw(), alternate.raw()) } {
            tracing::debug!("the high-density pointer image was not added");
        }
    }
    sdl3::mouse::Cursor::from_surface(surface, sized.hot_x as i32, sized.hot_y as i32)
        .map_err(|e| e.to_string())
}

/// The host's pointer as a picture, drawn on the stream where another
/// device, or someone at the computer, last put it. This viewer's own
/// pointer is the window's cursor, which wears the same shape and is
/// where its own mouse is; this one shows only while this viewer is not
/// the one moving it.
pub(super) struct PointerSprite {
    pub(super) texture: crate::text::TextTexture,
    /// Its hot spot, in the image's pixels, which are the stream's.
    hot: (f32, f32),
}

impl PointerSprite {
    pub(super) fn new(renderer: *mut sys::SDL_Renderer, image: &CursorImage) -> Option<Self> {
        let texture = crate::text::TextTexture::from_rgba(
            renderer,
            image.width as usize,
            image.height as usize,
            &image.rgba,
        )?;
        Some(Self {
            texture,
            hot: (image.hot_x as f32, image.hot_y as f32),
        })
    }

    /// Draws it with its hot spot at `at` (fractions of the picture, which
    /// is at `picture` in output pixels and `stream_width` stream pixels
    /// wide).
    pub(super) fn draw(
        &self,
        renderer: *mut sys::SDL_Renderer,
        at: (f64, f64),
        picture: &sys::SDL_FRect,
        stream_width: u32,
    ) {
        let k = picture.w / stream_width.max(1) as f32;
        let dst = sys::SDL_FRect {
            x: (picture.x + at.0 as f32 * picture.w - self.hot.0 * k).round(),
            y: (picture.y + at.1 as f32 * picture.h - self.hot.1 * k).round(),
            w: (self.texture.width * k).round().max(1.0),
            h: (self.texture.height * k).round().max(1.0),
        };
        self.texture.draw_into(renderer, &dst);
    }
}

/// This window as a drag out of the picture starts from it, on the
/// systems where one can.
pub(super) fn drag_surface(window: &sdl3::video::Window) -> Option<pace_viewer::drag::Surface> {
    use sdl3::sys::everything as sys;
    // SAFETY: SDL's property calls on the window's own thread, for a live
    // window; the values are only stored.
    unsafe {
        let props = sys::SDL_GetWindowProperties(window.raw());
        #[cfg(target_os = "linux")]
        {
            let x11 = sys::SDL_GetNumberProperty(props, sys::SDL_PROP_WINDOW_X11_WINDOW_NUMBER, 0);
            if x11 != 0 {
                return Some(pace_viewer::drag::Surface::X11 { window: x11 as u32 });
            }
            let display = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_WAYLAND_DISPLAY_POINTER,
                std::ptr::null_mut(),
            );
            let surface = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_WAYLAND_SURFACE_POINTER,
                std::ptr::null_mut(),
            );
            if display.is_null() || surface.is_null() {
                return None;
            }
            // SDL's own display and surface, alive with the window, whose
            // connection outlives every drag of this process.
            pace_viewer::drag::WaylandDrags::start(display, surface)
                .map(pace_viewer::drag::Surface::Wayland)
        }
        #[cfg(windows)]
        {
            let hwnd = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_WIN32_HWND_POINTER,
                std::ptr::null_mut(),
            );
            (!hwnd.is_null()).then_some(pace_viewer::drag::Surface::Windows {
                window: hwnd as isize,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let ns = sys::SDL_GetPointerProperty(
                props,
                sys::SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                std::ptr::null_mut(),
            );
            (!ns.is_null()).then_some(pace_viewer::drag::Surface::Mac { view: ns as usize })
        }
    }
}

/// Keys and buttons this viewer has pressed on the host and not released.
/// Only those are ever released: a key-up the host never saw go down (it
/// went down before a reconnect, or was part of a viewer shortcut) is not
/// sent.
#[derive(Default)]
pub(super) struct Held {
    pub(super) keys: Vec<u16>,
    pub(super) buttons: Vec<u8>,
}

impl Held {
    pub(super) fn key(&mut self, usage: u16, down: bool, input: &Session) {
        if down {
            if !self.keys.contains(&usage) {
                self.keys.push(usage);
            }
        } else if let Some(i) = self.keys.iter().position(|k| *k == usage) {
            self.keys.swap_remove(i);
        } else {
            return;
        }
        input.input(InputEvent::Key { usage, down });
    }

    pub(super) fn button(&mut self, button: u8, down: bool, input: &Session) {
        if down {
            if !self.buttons.contains(&button) {
                self.buttons.push(button);
            }
        } else if let Some(i) = self.buttons.iter().position(|b| *b == button) {
            self.buttons.swap_remove(i);
        } else {
            return;
        }
        input.input(InputEvent::Button { button, down });
    }

    /// Lets go of everything on the host.
    pub(super) fn release_all(&mut self, input: &Session) {
        for usage in self.keys.drain(..) {
            input.input(InputEvent::Key { usage, down: false });
        }
        for button in self.buttons.drain(..) {
            input.input(InputEvent::Button {
                button,
                down: false,
            });
        }
    }

    /// Forgets everything without telling the host, which released it all
    /// itself when the link dropped.
    pub(super) fn forget(&mut self) {
        self.keys.clear();
        self.buttons.clear();
    }
}

/// What a key is on the wire. SDL's scancodes are USB HID usages for
/// ordinary keys; the media keys have numbers of SDL's own.
pub(super) fn wire_usage(code: sdl3::keyboard::Scancode) -> Option<u16> {
    use pace_protocol::input::media;
    use sdl3::keyboard::Scancode as S;
    match code {
        S::MediaPlayPause | S::MediaPlay | S::MediaPause => Some(media::PLAY_PAUSE),
        S::MediaStop => Some(media::STOP),
        S::MediaPreviousTrack => Some(media::PREVIOUS),
        S::MediaNextTrack => Some(media::NEXT),
        _ => {
            let usage = code.to_i32();
            (0x04..=0xE7).contains(&usage).then_some(usage as u16)
        }
    }
}

/// Does what the touchscreen's gestures said. Direct mode names points of
/// the window; they travel through the same placement as the picture.
pub(super) fn touch_actions(
    output: TouchOutput,
    touchscreen: &mut crate::touchscreen::Touchscreen,
    placement: &Placement,
    density: (f32, f32),
    held: &mut Held,
    input: &Session,
) {
    let to = |at: TouchPoint| {
        let (x, y) = placement.normalize(at.x as f32 * density.0, at.y as f32 * density.1);
        InputEvent::PointerAbs { x, y }
    };
    let wire = |button: pace_client::MouseButton| match button {
        pace_client::MouseButton::Left => 1,
        pace_client::MouseButton::Middle => 2,
        pace_client::MouseButton::Right => 3,
        pace_client::MouseButton::Back => 4,
        pace_client::MouseButton::Forward => 5,
    };
    for action in output.actions {
        touchscreen.draws(&action, density);
        match action {
            TouchAction::PointerTo { at } => input.input(to(at)),
            // A touchscreen used as a trackpad: the movement, in window
            // units, moves the pointer from where it is, at the picture's
            // scale.
            TouchAction::PointerBy {
                dx,
                dy,
                since_ms,
                at_ms,
            } => {
                let per_point = f64::from(touchscreen.units_per_point().max(0.1));
                let shown_w = f64::from(placement.w / density.0.max(0.01)) / per_point;
                let shown_h = f64::from(placement.h / density.1.max(0.01)) / per_point;
                input.trackpad_move(
                    dx / per_point,
                    dy / per_point,
                    shown_w,
                    shown_h,
                    since_ms,
                    at_ms,
                );
            }
            TouchAction::Press { button } => held.button(wire(button), true, input),
            TouchAction::Release { button } => held.button(wire(button), false, input),
            TouchAction::Click { button, at } => {
                if let Some(at) = at {
                    input.input(to(at));
                }
                held.button(wire(button), true, input);
                held.button(wire(button), false, input);
            }
            TouchAction::Scroll { dx, dy } => input.wheel(dx, dy),
            _ => {}
        }
    }
}

/// Where the pointer last was over the window, in output pixels, and since
/// when it has rested on the top edge.
#[derive(Default)]
pub(super) struct Pointer {
    pub(super) at: (f32, f32),
    pub(super) on_edge_since: Option<Instant>,
}

/// How long the pointer rests on the top edge before the bar opens, so
/// passing over it on the way to the title bar does not open it.
pub(super) const HOT_EDGE_DWELL: Duration = Duration::from_millis(300);
/// How near a window's top the pointer opens the bar, in window units,
/// when it is not full screen: the title bar above takes a pointer that
/// overshoots, so the very last row is too thin a target.
pub(super) const WINDOW_TOP_EDGE: f32 = 6.0;
/// How near the window's top a finger opens the bar, in window units: a
/// finger cannot rest on the very last row of pixels as a pointer can.
pub(super) const TOUCH_TOP_EDGE: f32 = 12.0;

impl View<'_> {
    /// Show the pointer at the size the stream is shown at: stream pixels
    /// to screen pixels, then screen pixels to the window units SDL sizes
    /// cursors in. Rebuilt when a new image arrives or the window's scale
    /// has moved by more than a twentieth.
    pub(super) fn wear_cursor(&mut self, pass: &Pass) {
        if let Some(image) = &self.cursor_image {
            let wanted =
                pass.placement.w / self.video_size.0.max(1) as f32 / pass.density.0.max(0.01);
            if self.cursor_scale == 0.0 || (wanted / self.cursor_scale - 1.0).abs() > 0.05 {
                self.cursor_scale = wanted;
                match make_cursor(image, wanted, pass.density.0) {
                    Ok(cursor) => {
                        cursor.set();
                        self.remote_cursor = Some(cursor);
                    }
                    Err(e) => tracing::debug!("could not use the remote cursor: {e}"),
                }
            }
        }
    }

    /// The host's pointer, where another device or someone at the computer
    /// put it: drawn while this viewer is not the one moving it, and
    /// followed as it moves. A touchscreen used as a trackpad has no
    /// cursor of its own: the pointer is drawn where it steered it, in the
    /// same frame, without waiting for the computer.
    pub(super) fn follow_remote_pointer(&mut self, pass: &Pass) {
        // With the mouse locked this window shows no pointer of its own,
        // so it draws the host's, for a program that shows none itself.
        let follow = self.relative;
        if follow != self.pointer_followed {
            self.pointer_followed = follow;
            self.session.set_pointer_followed(follow);
        }
        let at = if self.touchscreen.trackpad() {
            self.session
                .pointer_drawn(crate::touchscreen::Touchscreen::now_ms())
        } else {
            self.session.remote_pointer()
        };
        let pointer_now = at.filter(|_| pass.live).map(|at| (at.x, at.y));
        if pointer_now != self.pointer_shown {
            self.pointer_shown = pointer_now;
            self.redraw = true;
        }
    }
}
