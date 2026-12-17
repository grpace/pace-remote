//! Sizes: the window's and the picture's at the start of each pass, the
//! window following the host's picture, the host told of the display the
//! window is on, and the pointer hidden over a full-screen picture.

use super::*;
use pace_network::lock::Locked;

impl View<'_> {
    /// The start of a pass: the sizes it works with.
    pub(super) fn begin(&mut self) -> Pass {
        let (out_w, out_h) = self
            .canvas
            .output_size()
            .unwrap_or((self.info.width, self.info.height));
        if (out_w, out_h) != self.sized {
            self.sized = (out_w, out_h);
            self.redraw = true;
        }
        let (win_w, win_h) = self.canvas.window().size();
        // Fit to Window or Actual Size, as chosen for this computer, once
        // it answered with its key.
        if !self.size_read && matches!(self.link, Link::Up) && self.pictured {
            self.size_read = true;
            self.size_choice = self.session.picture_size();
        }
        // A window of its own is the picture's: it fills it, unless Actual
        // Size was chosen (`monitors::fills`), and then the picture is as
        // large as the screen it stands for.
        let full = self.window_for;
        self.filled =
            pace_client::monitors::fills(self.size_choice, [full.0, full.1], [out_w, out_h], true);
        let placement = if self.filled {
            Placement::fit(
                (self.video_size.0 as f32, self.video_size.1 as f32),
                (out_w as f32, out_h as f32),
            )
        } else {
            Placement::actual((full.0 as f32, full.1 as f32), (out_w as f32, out_h as f32))
        };
        // Mouse positions arrive in window coordinates, which differ from
        // output pixels on high-density displays.
        let density = (
            out_w as f32 / win_w.max(1) as f32,
            out_h as f32 / win_h.max(1) as f32,
        );
        // Input reaches the host only while the link is known to be up,
        // and a picture shows what it does.
        let live = matches!(self.link, Link::Up) && !self.quiet && self.blank.is_none();
        // What a finger's distances are measured against: SDL's display
        // scale is pixels to a point, its density pixels to a window unit.
        let units_per_point = self.canvas.window().display_scale() / density.0.max(0.01);
        // The window's own controls follow the display's scale. On X11 that
        // scale is not in the density, whose pixels are the window's units.
        let ui_scale = self.canvas.window().display_scale().max(density.0).max(0.5);
        // The computer sends no larger a picture than the window draws
        // (`Session::set_view`, told once the size holds still): all of a
        // window that keeps its size, and for one that follows the
        // picture, the most it grows to, nine tenths of the screen's room,
        // whatever shape the next picture has.
        if !self.args.full_resolution {
            let (w, h) = if self.follows_picture() {
                (
                    (self.usable.0 * 9 / 10) as f32 * density.0,
                    (self.usable.1 * 9 / 10) as f32 * density.1,
                )
            } else {
                (out_w as f32, out_h as f32)
            };
            self.session.set_view(w.round() as u32, h.round() as u32);
        }
        if self.touch_sized != (win_w, win_h, units_per_point) {
            self.touch_sized = (win_w, win_h, units_per_point);
            self.touchscreen.set_window((win_w, win_h), units_per_point);
        }
        Pass {
            out: (out_w, out_h),
            win: (win_w, win_h),
            placement,
            density,
            live,
            ui_scale,
        }
    }

    /// Whether the window takes the picture's size as it changes: a plain
    /// window does; one maximized, full screen, sized with `--window` or
    /// resized by the person keeps its size and scales the picture into
    /// it.
    fn follows_picture(&self) -> bool {
        !self.fullscreen
            && self.args.window.is_none()
            && !self.sized_by_person
            && !self.canvas.window().is_maximized()
    }

    /// The window is on another display now, or went full screen on one:
    /// the host hears of its size, so a screen made for this device and
    /// the most it sends follow the window.
    pub(super) fn follow_display(&mut self) {
        if self.display_moved
            && let Ok(display) = self.canvas.window().get_display()
        {
            self.refresh_ns = super::setup::refresh_ns(&display);
        }
        self.pace();
        if std::mem::take(&mut self.display_moved)
            && !self.args.full_resolution
            && let Some(facts) = self
                .canvas
                .window()
                .get_display()
                .ok()
                .and_then(|d| crate::full_screen::display_facts(&d))
            && self.told_display != Some(facts)
        {
            let ([w, h], scale, fps) = facts;
            tracing::info!(
                "the window is on a display of {w}x{h} at {scale}% and {fps} Hz; telling the host"
            );
            self.session.set_display(w, h);
            self.session.set_display_scale(scale);
            self.session.set_screen_fps(fps);
            self.told_display = Some(facts);
        }
    }

    /// In full screen the pointer hides when it rests over the picture,
    /// and any movement shows it.
    pub(super) fn hide_pointer(&mut self, pass: &Pass) {
        let hide = self.full.hides_pointer(
            self.fullscreen && pass.live,
            !self.relative
                && !self.bar.is_open()
                && self.asking.is_none()
                && !self.touchscreen.touching(),
        );
        if hide && !self.full.pointer_hidden {
            self.full.pointer_hidden = true;
            self.mouse.show_cursor(false);
        }
    }

    /// The picture's size, followed: a new full size moves a plain window
    /// to it.
    pub(super) fn follow_size(&mut self, frame: Option<&Decoded>) {
        let Some(frame) = frame else {
            return;
        };
        let size = (frame.width as u32, frame.height as u32);
        let reduced = frame.meta.is_some_and(|m| m.reduced);
        if size != self.video_size {
            let (w, h) = self.canvas.window().size();
            if reduced {
                tracing::info!(
                    "the picture is {}x{}, made smaller for the network; \
                     drawn scaled up in the {w}x{h} window",
                    size.0,
                    size.1
                );
            } else if size == self.window_for {
                tracing::info!(
                    "the picture is back to its full size, {}x{}, in the {w}x{h} window",
                    size.0,
                    size.1
                );
            }
        }
        // The host's screen changed size. A plain window follows it, so
        // one stream pixel still lands on one screen pixel. A window
        // that is maximized, full screen, sized with `--window` or
        // resized by the person keeps its size and scales the picture
        // into it, as does every window while the picture is made smaller
        // for the network.
        // A picture the host sends smaller than its screen on purpose (a
        // preset that favors motion) stands for that screen: the window
        // keeps that size and draws it scaled up.
        let stands = self.monitor_list.as_ref().map_or(size, |list| {
            let [w, h] = pace_client::monitors::stands_for(list, [size.0, size.1]);
            (w, h)
        });
        let follow = !reduced && stands != self.window_for;
        if follow {
            self.window_for = stands;
        }
        if follow
            && !self.fullscreen
            && self.args.window.is_none()
            && !self.sized_by_person
            && !self.canvas.window().is_maximized()
        {
            let density = self.canvas.window().pixel_density();
            let (w, h) = initial_window_size(stands, self.usable, density);
            tracing::info!(
                "the picture's full size is now {}x{} (sent at {}x{}); the window follows it at {w}x{h}",
                stands.0,
                stands.1,
                size.0,
                size.1
            );
            let _ = self.canvas.window_mut().set_size(w.max(1), h.max(1));
            self.asked_size = Some((w.max(1), h.max(1)));
            // A picture that grew (another of the host's monitors,
            // larger) keeps the window on its screen.
            if let Ok(bounds) = self
                .canvas
                .window()
                .get_display()
                .and_then(|d| d.get_usable_bounds())
            {
                let (x, y) = self.canvas.window().position();
                let fit = |at: i32, len: u32, start: i32, room: u32| {
                    at.min(start + room as i32 - len as i32).max(start)
                };
                let to = (
                    fit(x, w, bounds.x(), bounds.width()),
                    fit(y, h, bounds.y(), bounds.height()),
                );
                if to != (x, y) {
                    self.canvas.window_mut().set_position(
                        sdl3::video::WindowPos::Positioned(to.0),
                        sdl3::video::WindowPos::Positioned(to.1),
                    );
                }
            }
        }
        self.video_size = size;
    }

    /// Whether pictures wait for their refresh (`pace_client::Pacer`): only
    /// in a window that waits for the display's refresh, with a known
    /// refresh, and a preset that favors motion. `PACE_SMOOTH_PRESENT=0`
    /// or `1` says so instead of the preset, to compare the two.
    fn pace(&mut self) {
        let wanted = match std::env::var("PACE_SMOOTH_PRESENT").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => self.session.smooth_presents(),
        };
        let paced = self.args.vsync && self.refresh_ns > 0 && wanted;
        if paced != self.paced {
            self.paced = paced;
            tracing::info!(
                "pictures {}",
                if paced {
                    "wait for their turn at the display's refresh"
                } else {
                    "are shown as soon as they are decoded"
                }
            );
        }
        let mut pacer = self.handoff.pacer.locked();
        pacer.set_on(paced);
        if !paced {
            pacer.no_vsync();
        }
    }

    /// How long before its refresh a picture is drawn: half a refresh
    /// when paced, as the swap then waits for the refresh it is due at.
    pub(super) fn pace_lead_ns(&self) -> i64 {
        if self.paced { self.refresh_ns / 2 } else { 0 }
    }
}
