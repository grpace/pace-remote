//! The window's start and end: the shell taken apart into what the loop
//! keeps, the way pictures will be drawn chosen, and at the end everything
//! let go in the order the GPU needs.

use super::*;

impl<'a> View<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        mut shell: Shell,
        args: &'a ConnectArgs,
        info: &'a StreamInfo,
        stream: &Started,
        handoff: &'a Handoff,
        session: &'a std::sync::Arc<Session>,
        audio: &'a mut Audio,
        events: &'a std::sync::mpsc::Receiver<Said>,
    ) -> anyhow::Result<Self> {
        // The size the picture stands for: the host's screen, when a
        // preset has it sent smaller.
        let stands = session
            .monitor_list()
            .map_or((info.width, info.height), |list| {
                let [w, h] = pace_client::monitors::stands_for(&list, [info.width, info.height]);
                (w, h)
            });
        let asked = shell.show(args, info, stands);
        // Taken apart in the order the old window's setup made them, so that
        // an early return drops them in Vulkan's order too (the reverse).
        let sdl = shell.opening.sdl;
        let video = shell.opening.video;
        let display = shell.opening.display;
        let present_device = shell.present_device;
        let renderer_device = shell.renderer_device;
        let gpu_surface = shell.gpu_surface;
        let presenter = shell.presenter;
        let canvas = shell.canvas;
        let renderer_name = shell.renderer_name;
        let software = shell.software;
        let usable = shell.usable.unwrap_or((info.width, info.height));
        let wayland = video.current_video_driver() == "wayland";
        if presenter.is_some() {
            handoff.control.keep_on_gpu.store(true, Ordering::Relaxed);
        }
        let renderer = canvas.raw();
        // Elsewhere the window's own renderer draws them from the GPU
        // (`present.rs`): Metal on a Mac, Direct3D 11 on Windows. Declared
        // after the canvas, and dropped before it at the end.
        let mut direct: Option<Box<dyn present::Direct>> = None;
        if presenter.is_none() && args.present == crate::Present::Auto && !args.beacon {
            let session = present::Session {
                renderer,
                renderer_name: &renderer_name,
                device: stream.device.as_ref(),
                renderer_device: renderer_device.as_ref(),
                codec: stream.codec,
                chroma: stream.chroma,
                decode_threads: args.decode_threads,
                scaler: args.scaler(),
                sharp_forced: args.sharp_forced(),
            };
            match present::direct(&session, handoff) {
                Ok(found) => direct = found,
                Err(e) => {
                    tracing::info!("pictures will be copied through system memory: {e:#}")
                }
            }
        }
        tracing::info!(
            "presenting with SDL's {renderer_name} renderer, vsync {}{}{}",
            args.vsync,
            match &software {
                Some(name) => format!(
                    ", drawn in software ({name}): a picture shown pixel for pixel is \
                     sampled without filtering"
                ),
                None => String::new(),
            },
            match &direct {
                Some(direct) => format!(
                    ", decoded pictures straight from the GPU {}",
                    direct.starts()
                ),
                None if presenter.is_some() => {
                    ", decoded pictures straight from the GPU".to_owned()
                }
                None => String::new(),
            }
        );
        let mouse = sdl.mouse();
        // Game controllers, unless turned off (`crate::gamepad`).
        let gamepads = if args.no_gamepads {
            None
        } else {
            pace_viewer::gamepad::Gamepads::new(&sdl)
        };
        let pump = sdl
            .event_pump()
            .map_err(|e| anyhow!("couldn't read input: {e}"))?;
        // Other threads wake the loop from here on (`crate::wake`); dropped
        // before SDL stops, being declared after it.
        let armed = crate::wake::Armed::new(video.current_video_driver());
        // Without an event type of its own to be woken with, the loop looks
        // every millisecond, as it did before it could sleep.
        let spin = armed.is_none();
        let fail_after: Option<u32> = std::env::var("PACE_TEST_PRESENT_FAILS")
            .ok()
            .and_then(|n| n.parse().ok())
            .filter(|n| *n > 0);

        #[cfg(target_os = "macos")]
        let watching_glass = args.stats_json.is_some()
            && renderer_name == "metal"
            // SAFETY: the renderer is live; its layer lives as long as it does.
            && glass::watch(unsafe { sys::SDL_GetRenderMetalLayer(renderer) });
        #[cfg(not(target_os = "macos"))]
        let watching_glass = false;

        let frame_trace = std::env::var_os("PACE_VIEW_FRAME_TRACE")
            .filter(|p| !p.is_empty())
            .and_then(|p| std::fs::File::create(p).ok())
            .map(|file| {
                use std::io::Write;
                let mut w = std::io::BufWriter::new(file);
                let _ = writeln!(
                    w,
                    "unix_ms bytes end_to_end_ms host_ms network_ms decode_ms present_ms"
                );
                w
            });
        motion::watch(|| {});
        // `--fullscreen`: full screen from the start, on the display the window
        // opened on, as the bar's button does it. Asked once the window
        // draws: a window made full screen, or put in full screen before its
        // renderer was made, kept its first size on Wayland and drew the
        // picture stretched.
        let mut actions = Vec::new();
        if args.fullscreen {
            actions.push(Action::FullScreen);
        }
        let told_display = (!args.full_resolution)
            .then(|| display.as_ref().and_then(crate::full_screen::display_facts))
            .flatten();
        let mut sharing = crate::share::Sharing::new(args.send_files.clone(), !args.no_clipboard);
        session.set_focused(crate::clipboard::window_focused());
        session.set_claimer(sharing.claimer());
        let drag_surface = drag_surface(canvas.window());
        let video_size = (info.width, info.height);
        let mut view = Self {
            args,
            info,
            handoff,
            session,
            audio,
            events,
            text_cache: TextCache::default(),
            pointer_sprite: None,
            texture: None,
            remote_cursor: None,
            scaling: scaler::Scaling::new(
                args.scaler(),
                args.sharp_forced(),
                renderer_name.clone(),
                software.clone(),
            ),
            picture_serial: 0,
            gpu_textures: None,
            presenter,
            direct,
            canvas,
            gpu_surface,
            present_device,
            renderer_device,
            renderer,
            software: software.is_some(),
            gpu_shown: None,
            direct_shown: false,
            taking: Default::default(),
            drawn: None,
            device_reset: false,
            fail_after,
            font: Font::new(),
            usable,
            wayland,
            spin,
            due: None,
            sized: (0, 0),
            redraw: false,
            stats: Stats::with_history(
                args.stats_json.is_some()
                    || args.duration.is_some()
                    || args.beacon
                    || args.click_every_ms.is_some(),
            ),
            watching_glass,
            on_glass: Vec::new(),
            redials: 0,
            started: Instant::now(),
            last_log: Instant::now(),
            last_click: Instant::now(),
            pending_click: None,
            last_toggle: None,
            beacon_size: 100,
            last_timecode: None,
            frame_trace,
            cursor_image: None,
            cursor_scale: 0.0,
            video_size,
            window_for: stands,
            host_name: String::new(),
            codec: stream_words(stream),
            encoder: info.encoder.clone(),
            monitor_list: session.monitor_list(),
            monitors_read: Instant::now(),
            link: Link::Up,
            quiet: false,
            pictured: false,
            connected_at: Instant::now(),
            host_no_picture: None,
            blank: None,
            reported: crate::report::Reported::default(),
            again: None,
            host_rate: HostRate::default(),
            measured: Measured::default(),
            presets: session.picture_presets(),
            picture_state: None,
            state_cue_until: None,
            copied_at: None,
            state_chip: None,
            over_state_chip: false,
            here: Vec::new(),
            here_lines: Vec::new(),
            host_read: Instant::now(),
            recent: Recent::new(),
            held: Held::default(),
            touchscreen: crate::touchscreen::Touchscreen::new(args.data_dir.clone()),
            touch_sized: (0, 0, 0.0),
            fullscreen: false,
            keyboard_grab: false,
            asked_size: Some(asked),
            quiet_retry: None,
            sized_by_person: false,
            size_choice: None,
            size_read: false,
            filled: true,
            relative: false,
            motion_rest: (0.0, 0.0),
            wheel_rest: (0.0, 0.0),
            picking: false,
            pointer: Pointer::default(),
            pointer_shown: None,
            pointer_followed: false,
            asks: Vec::new(),
            actions,
            bar: Bar::default(),
            not_live: crate::session_bar::NotLive::default(),
            banner: crate::session_bar::Banner::default(),
            notice: None,
            offer_due: false,
            notice_at: None,
            notice_pressed: false,
            notice_finger: None,
            asking: None,
            asking_buttons: None,
            overlay_drawn: Instant::now(),
            bar_in: Tween::default(),
            banner_in: Tween::default(),
            panel_in: Tween::default(),
            picture_in: Tween::default(),
            last_banner: None,
            motion_drawn: Instant::now(),
            full: crate::full_screen::FullScreen::new(args.data_dir.clone()),
            no_picture_read: Instant::now(),
            told_display,
            display_moved: false,
            refresh_ns: display.as_ref().map_or(1_000_000_000 / 60, refresh_ns),
            paced: false,
            last_presented_us: None,
            docked: false,
            sharing,
            drag_out: pace_viewer::drag::DragOut::default(),
            drag_surface,
            _armed: armed,
            pump,
            gamepads,
            mouse,
            _display: display,
            video,
            sdl,
        };
        view.host_name = view.shown(info);
        // Capture Keys was on in the app's tab it came from (Pop Out).
        if view.args.capture_keys {
            view.keyboard_grab = true;
            view.canvas.window_mut().set_keyboard_grab(true);
        }
        Ok(view)
    }

    /// The fleet's name for the computer, or the one the app passed, never
    /// an address when either is known.
    pub(super) fn shown(&self, info: &StreamInfo) -> String {
        match (&info.fleet_member, &self.args.name) {
            (None, Some(name)) => pace_protocol::text::shown_within(name, 64).into_owned(),
            _ => shown_name(info).to_owned(),
        }
    }

    /// Lets go of the host, then of everything the window made, in the
    /// order the GPU needs.
    pub(super) fn finish(mut self) -> Outcome {
        // Let go of everything before the goodbye, so nothing stays held on a
        // host that does not notice the viewer leaving.
        if matches!(self.link, Link::Up) {
            self.held.release_all(self.session);
            if let Some(g) = &mut self.gamepads {
                g.release_all(self.session);
            }
        }
        self.keep_last_look();
        self.stats.superseded = self.handoff.superseded.load(Ordering::Relaxed);
        let recovery = self.session.recovery();
        self.stats.keyframe_requests = recovery.keyframe_requests;
        self.stats.recovery = crate::stats::Recovery {
            frames_rebuilt: recovery.frames_rebuilt,
            packets_resent: recovery.packets_resent,
            resend_requests: recovery.resend_requests,
            frames_given_up: recovery.frames_given_up,
            recovered: recovery.recovered,
        };
        drop(self.text_cache);
        drop(self.pointer_sprite);
        drop(self.texture);
        drop(self.remote_cursor);
        // The decode thread may still hand over a picture or two: they are
        // dropped unseen. Then, in the order Vulkan needs: the textures that
        // wrap the presenter's pictures, the pictures, the renderer, its
        // surface, and last the device (`present_device`, with the decoder's
        // own reference).
        self.handoff
            .control
            .keep_on_gpu
            .store(false, Ordering::Relaxed);
        drop(self.scaling);
        drop(self.gpu_textures);
        drop(self.presenter);
        // The renderer's own presenter: its textures, and the pictures it
        // kept from the decoder.
        drop(self.direct);
        drop(self.canvas);
        drop(self.gpu_surface);
        drop(self.present_device);
        drop(self.renderer_device);
        if self.docked {
            crate::report::last("docked", "");
        }
        // The rest, SDL's own last, go as `self` does, in the order they
        // are declared.
        Outcome {
            stats: self.stats,
            again: self.again,
            ended: match self.link {
                Link::Ended { panel, .. } => Some(format!("{} {}", panel.title, panel.body)),
                _ => None,
            },
        }
    }
}

/// For the Statistics panel: the codec and chroma the stream uses.
pub(super) fn stream_words(stream: &Started) -> String {
    format!("{} {}", stream.codec.label(), stream.chroma.label())
}

/// How often `display` refreshes, in nanoseconds. A display that does
/// not say is taken for 60 Hz, as SDL takes it when it waits for the
/// refresh itself.
pub(super) fn refresh_ns(display: &sdl3::video::Display) -> i64 {
    let fps = crate::full_screen::display_facts(display)
        .map(|(_, _, fps)| fps)
        .filter(|&fps| fps > 0)
        .unwrap_or(60);
    1_000_000_000 / i64::from(fps)
}
