//! `pace-remote`: the desktop app. Your fleet's machines at a glance, and
//! one click to open one, in a tab of the app's own window: screens,
//! terminals and files side by side. It calls the same fleet code as the
//! `pace` command, runs its sessions on `pace_client` as every client
//! does, starts the `pace-viewer` program beside it for a screen in a
//! window of its own, and asks `pace-host` about this computer.

// No console window behind the app on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// A lock is taken as a panic left it (`pace_network::lock`), so one bug
// on a thread does not panic every thread after it; what may fail says so.
#![cfg_attr(not(test), deny(clippy::unwrap_used))]

mod acknowledgements;
mod app;
mod clip;
mod clock;
mod corners;
mod crash;
mod desk;
mod files;
mod files_view;
mod fleet;
mod fleet_table;
mod flow;
mod grab;
mod groups;
mod help;
mod home;
mod input;
mod local_pick;
#[cfg(target_os = "macos")]
mod mac_notify;
mod motion;
mod offer;
mod ops;
mod pacing;
mod pads;
mod pages;
mod permissions;
mod pictures;
mod presence;
mod screen;
mod setup;
mod shell;
mod sidebar;
mod tailnet;
mod terminal;
mod theme;
mod titlebar;
mod transfers;
mod tray;
#[cfg(target_os = "linux")]
mod wayland_drop;
mod widgets;
mod workspace;

use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "pace-remote", version = pace_update::version_line(), about = "Use every computer you own from whichever device you are holding")]
struct Cli {
    /// This machine's Pace Remote directory, holding `fleet`, `viewer` and
    /// `host`, as for the `pace` command. By default the same places the
    /// other programs use.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    /// Read the tailnet's devices from this file instead of Tailscale: for
    /// trying the app on one machine, and for screenshots without real
    /// device names. See docs/getting-started.md.
    #[arg(long)]
    demo_tailnet: Option<PathBuf>,
    /// A link to open: an invite to be someone's guest
    /// (`https://remote.greg.tech/guest#…`, or `paceremote://guest/…` as its
    /// page hands it over), as the system hands it over when one is
    /// clicked. Join as a Guest opens with it.
    #[arg(value_name = "LINK")]
    link: Option<String>,
}

fn main() {
    if let Err(e) = run() {
        eprintln!(
            "{}",
            pace_protocol::text::error_line("pace-remote", None, &format!("{e:#}"))
        );
        pace_viewer::end(1);
    }
    // A screen's decoder that has not let go by now (`App::close_screens`)
    // is not waited for at exit.
    pace_viewer::end(0);
}

fn run() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    pace_clipboard::mac::keeper_if_asked();
    // A session's thread never waits for the terminal (`pace_network::log`).
    let (lines, _log) = pace_network::log::to_stderr();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_writer(move || lines.clone())
        .init();
    let _timer = pace_network::high_res_timer();
    // Set before anything starts SDL (a tab's sound, the controllers): it
    // would take Ctrl+C and the system's request to stop, which this app
    // never reads from it, and the app could then only be killed.
    pace_viewer::sdl3::hint::set("SDL_NO_SIGNAL_HANDLERS", "1");
    let cli = Cli::parse();
    // A Mac hands a clicked link over as an event (`pace_sign::opened`).
    pace_sign::opened::listen();
    let paths = pace_cli::Paths::new(cli.data_dir)?;
    crash::note_panics(ops::app_dir(paths.data_dir.as_deref()));
    // Running already (perhaps in the tray, perhaps with no icon): that
    // copy shows its window, and this one is not needed.
    if tray::show_running(
        &ops::app_dir(paths.data_dir.as_deref()),
        cli.link.as_deref(),
    ) {
        return Ok(());
    }
    // This device's ssh_config follows each roster the app takes.
    pace_cli::ssh_setup::follow(&paths);
    // Which Tailscale this device uses is its folder's choice: named here,
    // or the Fleet page would know only the Tailscale app until a session
    // opened.
    pace_network::tailnet::set_home(paths.tailnet_home());
    let tailnet = match &cli.demo_tailnet {
        Some(file) => tailnet::Source::demo(file)
            .map_err(|e| anyhow::anyhow!("couldn't read {}: {e}", file.display()))?,
        None => tailnet::Source::System,
    };
    let make_options = || eframe::NativeOptions {
        viewport: titlebar::builder(
            eframe::egui::ViewportBuilder::default()
                .with_title("Pace Remote")
                .with_app_id("pace-remote")
                .with_inner_size([1120.0, 760.0])
                .with_min_inner_size([760.0, 540.0])
                .with_icon(icon()),
        ),
        centered: true,
        // A picture is drawn and presented as it arrives, not at the next
        // refresh (`pacing`).
        #[cfg(target_os = "linux")]
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: pacing::vsync(),
            ..Default::default()
        },
        #[cfg(not(target_os = "linux"))]
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            surface: eframe::egui_wgpu::SurfaceConfig {
                present_mode: if pacing::vsync() {
                    eframe::wgpu::PresentMode::AutoVsync
                } else {
                    eframe::wgpu::PresentMode::AutoNoVsync
                },
                desired_maximum_frame_latency: Some(1),
            },
            ..Default::default()
        },
        ..Default::default()
    };
    // eframe's own event loop, with the screens' keys and pointer taken
    // from it as they arrive (`input`).
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut event_loop = winit::event_loop::EventLoop::<eframe::UserEvent>::with_user_event()
        .build()
        .map_err(|e| anyhow::anyhow!("couldn't open the window: {e}"))?;
    let lifecycle = std::sync::Arc::new(input::WindowLifecycle::default());
    lifecycle.set_proxy(event_loop.create_proxy());
    pacing::set_waker(
        event_loop.create_proxy(),
        input::WindowLifecycle::is_wayland(),
    );
    let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

    #[cfg(target_os = "linux")]
    if input::WindowLifecycle::is_wayland() {
        use winit::platform::pump_events::EventLoopExtPumpEvents;
        use winit::platform::run_on_demand::EventLoopExtRunOnDemand;

        struct FlushOnly;
        impl winit::application::ApplicationHandler<eframe::UserEvent> for FlushOnly {
            fn resumed(&mut self, _: &winit::event_loop::ActiveEventLoop) {}
            fn window_event(
                &mut self,
                _: &winit::event_loop::ActiveEventLoop,
                _: winit::window::WindowId,
                _: winit::event::WindowEvent,
            ) {
            }
        }

        let mut pending_link = cli.link;
        let mut pending_choice: Option<tray::Choice> = None;
        let mut pending_problem: Option<ops::Problem> = None;
        loop {
            let taps = std::sync::Arc::new(input::Taps::default());
            let run_paths = paths.clone();
            let run_tailnet = tailnet.clone();
            let link = pending_link.take();
            let choice = pending_choice.take();
            let problem = pending_problem.take();
            let app = eframe::create_native(
                "Pace Remote",
                make_options(),
                Box::new({
                    let (taps, lifecycle, opened) =
                        (taps.clone(), lifecycle.clone(), opened.clone());
                    move |cc| {
                        let mut app = app::App::new(cc, run_paths, run_tailnet, taps, lifecycle)?;
                        if let Some(link) = link {
                            app.open_link(&link);
                        }
                        if let Some(choice) = choice {
                            app.env.send(ops::Event::Tray(choice));
                        }
                        if let Some(problem) = problem {
                            app.fail(problem);
                        }
                        opened.store(true, std::sync::atomic::Ordering::Relaxed);
                        Ok(Box::new(app))
                    }
                }),
                &event_loop,
            );
            let mut tap = input::Tap {
                app,
                taps,
                grab: grab::KeyGrab::default(),
                lifecycle: lifecycle.clone(),
                pacer: Default::default(),
            };
            event_loop
                .run_app_on_demand(&mut tap)
                .map_err(|e| anyhow::anyhow!("couldn't open the window: {e}"))?;
            // Drop eframe completely so EpiIntegration's Arc<Window> hits 0,
            // then pump once so winit sends xdg_toplevel.destroy() right away.
            drop(tap);
            let _ = event_loop
                .pump_app_events(Some(std::time::Duration::from_millis(20)), &mut FlushOnly);
            if !lifecycle.is_hidden() {
                break;
            }
            // Window is genuinely destroyed; keep the tray icon and
            // single-instance listener alive at ~0% CPU until restored or quit.
            let (wake_tx, wake_rx) = std::sync::mpsc::channel();
            lifecycle.set_wake(Some(wake_tx.clone()));
            let mut tray = lifecycle.take_tray();
            let (share_tx, share_rx) = std::sync::mpsc::channel::<Result<bool, (bool, String)>>();
            let mut toggling_share = false;
            let mut restore = false;
            loop {
                if let Some(t) = &mut tray {
                    t.follow_sign();
                }
                while let Ok(outcome) = share_rx.try_recv() {
                    toggling_share = false;
                    match outcome {
                        Ok(now_on) => {
                            if let Some(t) = &mut tray {
                                t.set_sharing(now_on);
                            }
                        }
                        Err((target_on, detail)) => {
                            // Needs user attention (e.g. permissions or setup):
                            // reopen the window and show the failure reason.
                            let title = if target_on {
                                "Couldn't start sharing"
                            } else {
                                "Couldn't stop sharing"
                            };
                            pending_problem = Some(ops::Problem::new(title, detail));
                            pending_choice = Some(tray::Choice::Show);
                            restore = true;
                        }
                    }
                }
                if restore {
                    break;
                }
                match wake_rx.recv_timeout(std::time::Duration::from_millis(250)) {
                    Ok(tray::Choice::Show) => {
                        restore = true;
                        break;
                    }
                    Ok(tray::Choice::Link(link)) => {
                        pending_link = Some(link);
                        restore = true;
                        break;
                    }
                    Ok(tray::Choice::ToggleSharing) => {
                        if toggling_share {
                            continue;
                        }
                        let currently_on = tray.as_ref().and_then(|t| t.sharing()).unwrap_or(false);
                        let target_on = !currently_on;
                        // System-service hosts (needing pkexec) and stand-in demo
                        // hosts run through the app's own ops::host_change path.
                        // Carry the explicit target direction so the freshly
                        // recreated App does not see an unpopulated `facts.running`.
                        if paths.system_service().is_some() || tailnet.is_demo() {
                            pending_choice = Some(tray::Choice::SetSharing(target_on));
                            restore = true;
                            break;
                        }
                        toggling_share = true;
                        // Toggle sharing headlessly without forcing the window open.
                        let data_dir = paths.data_dir.clone();
                        let reply = share_tx.clone();
                        std::thread::spawn(move || {
                            let mut cmd =
                                std::process::Command::new(pace_cli::engine_program("pace"));
                            if let Some(dir) = data_dir {
                                cmd.arg("--data-dir").arg(dir);
                            }
                            cmd.args(["share", if target_on { "on" } else { "off" }]);
                            match cmd.output() {
                                Ok(out) if out.status.success() => {
                                    let _ = reply.send(Ok(target_on));
                                }
                                Ok(out) => {
                                    let stderr = String::from_utf8_lossy(&out.stderr);
                                    let why = stderr
                                        .lines()
                                        .rev()
                                        .find(|l| !l.trim().is_empty())
                                        .map(|l| l.trim().to_owned())
                                        .unwrap_or_else(|| {
                                            "Open This Computer to check permissions and host status."
                                                .to_owned()
                                        });
                                    let _ = reply.send(Err((target_on, why)));
                                }
                                Err(e) => {
                                    let _ = reply.send(Err((
                                        target_on,
                                        format!("Couldn't start pace: {e}"),
                                    )));
                                }
                            }
                        });
                    }
                    Ok(
                        choice @ (tray::Choice::Open(_)
                        | tray::Choice::AddDevice
                        | tray::Choice::InviteGuest(_)
                        | tray::Choice::SetSharing(_)
                        | tray::Choice::OpenSettings),
                    ) => {
                        pending_choice = Some(choice);
                        restore = true;
                        break;
                    }
                    Ok(tray::Choice::End(id)) => {
                        if let Some(t) = &tray {
                            t.end(id);
                        }
                    }
                    Ok(tray::Choice::Quit)
                    | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        break;
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            // Detach `wake` BEFORE draining any remaining buffered choices so
            // nothing sent right around restore is lost when `wake_rx` drops.
            lifecycle.set_wake(None);
            while let Ok(extra) = wake_rx.try_recv() {
                lifecycle.requeue(extra);
            }
            drop(wake_tx);
            if !restore {
                break;
            }
            lifecycle.stash_tray(tray);
        }
        anyhow::ensure!(
            opened.load(std::sync::atomic::Ordering::Relaxed),
            "couldn't open the window: no display, or no way to draw on it"
        );
        return Ok(());
    }

    let taps = std::sync::Arc::new(input::Taps::default());
    let app = eframe::create_native(
        "Pace Remote",
        make_options(),
        Box::new({
            let (taps, lifecycle, opened) = (taps.clone(), lifecycle.clone(), opened.clone());
            move |cc| {
                let mut app = app::App::new(cc, paths, tailnet, taps, lifecycle)?;
                if let Some(link) = cli.link {
                    app.open_link(&link);
                }
                opened.store(true, std::sync::atomic::Ordering::Relaxed);
                Ok(Box::new(app))
            }
        }),
        &event_loop,
    );
    let mut tap = input::Tap {
        app,
        taps,
        grab: grab::KeyGrab::default(),
        lifecycle,
        pacer: Default::default(),
    };
    event_loop
        .run_app(&mut tap)
        .map_err(|e| anyhow::anyhow!("couldn't open the window: {e}"))?;
    anyhow::ensure!(
        opened.load(std::sync::atomic::Ordering::Relaxed),
        "couldn't open the window: no display, or no way to draw on it"
    );
    Ok(())
}

/// The window icon: the kit's app icon (`brand/icon/png/`).
fn icon() -> eframe::egui::IconData {
    eframe::icon_data::from_png_bytes(pace_brand::icon::PNG_256)
        .expect("the kit's icon is a valid PNG")
}
