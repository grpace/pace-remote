//! Draws the latency timecode in the top-left corner of an X display and
//! flips its last cell on every click. Run it on the display a host shares;
//! `pace-viewer --beacon` reads it back from the video.

#[cfg(not(unix))]
fn main() {
    eprintln!("pace-beacon draws on an X display and runs on Linux only.");
    std::process::exit(1);
}

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    unix::main()
}

#[cfg(unix)]
mod unix {
    use anyhow::Context;
    use clap::Parser;
    use pace_measure::{CELL_H, CELL_W, HEIGHT, Reading, WIDTH, now_ms};
    use std::{
        os::fd::AsRawFd,
        time::{Duration, Instant},
    };
    use x11rb::{
        connection::Connection,
        protocol::{Event, xproto::*},
        rust_connection::RustConnection,
    };

    #[derive(Parser)]
    #[command(about = "Draw a timecode for measuring remote desktop latency")]
    struct Cli {
        /// X display to draw on. Defaults to $DISPLAY.
        #[arg(long)]
        display: Option<String>,
        /// Redraws per second. High rates measure the pipeline under constant
        /// change; low rates leave the screen idle between draws.
        #[arg(long, default_value_t = 240.0)]
        hz: f64,
    }

    pub fn main() -> anyhow::Result<()> {
        let cli = Cli::parse();
        let (conn, screen_num) = RustConnection::connect(cli.display.as_deref())
            .context("cannot connect to the X display")?;
        let screen = &conn.setup().roots[screen_num];
        let (window, pixmap, white, black) = (
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
        );
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            screen.root,
            0,
            0,
            WIDTH as u16,
            HEIGHT as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(screen.black_pixel)
                // No window manager decorations or placement: the strip must
                // sit exactly at the corner.
                .override_redirect(1)
                .event_mask(EventMask::BUTTON_PRESS | EventMask::EXPOSURE),
        )?;
        conn.create_pixmap(
            screen.root_depth,
            pixmap,
            window,
            WIDTH as u16,
            HEIGHT as u16,
        )?;
        conn.create_gc(
            white,
            window,
            &CreateGCAux::new().foreground(screen.white_pixel),
        )?;
        conn.create_gc(
            black,
            window,
            &CreateGCAux::new().foreground(screen.black_pixel),
        )?;
        conn.map_window(window)?;
        conn.flush()?;

        let interval = Duration::from_secs_f64(1.0 / cli.hz.max(0.1));
        let mut toggle = false;
        let mut next_draw = Instant::now();
        loop {
            let mut redraw = false;
            while let Some(event) = conn.poll_for_event()? {
                match event {
                    Event::ButtonPress(_) => {
                        toggle = !toggle;
                        redraw = true;
                    }
                    Event::Expose(_) => redraw = true,
                    _ => {}
                }
            }
            let now = Instant::now();
            if now >= next_draw {
                redraw = true;
                next_draw = now + interval;
            }
            if redraw {
                // Keep the strip above anything mapped later.
                conn.configure_window(
                    window,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                )?;
                let cells = Reading {
                    time_ms: now_ms(),
                    toggle,
                }
                .cells();
                let rects = |on: bool| -> Vec<Rectangle> {
                    cells
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| **c == on)
                        .map(|(i, _)| Rectangle {
                            x: (i * CELL_W) as i16,
                            y: 0,
                            width: CELL_W as u16,
                            height: CELL_H as u16,
                        })
                        .collect()
                };
                // Draw off screen, then show it in one request, so a capture
                // never sees half of one timecode and half of the next.
                conn.poly_fill_rectangle(pixmap, black, &rects(false))?;
                conn.poly_fill_rectangle(pixmap, white, &rects(true))?;
                conn.copy_area(
                    pixmap,
                    window,
                    white,
                    0,
                    0,
                    0,
                    0,
                    WIDTH as u16,
                    HEIGHT as u16,
                )?;
                conn.flush()?;
            }
            let wait = next_draw.saturating_duration_since(Instant::now());
            let mut fd = libc::pollfd {
                fd: conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // Sleep until the next draw or the next click, whichever is first.
            // SAFETY: one valid pollfd for the live connection's descriptor.
            unsafe { libc::poll(&mut fd, 1, wait.as_millis().min(1000) as i32) };
            if wait < Duration::from_millis(1) && !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }
    }
}
