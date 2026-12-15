//! Test content for comparing remote desktop products: the same pictures,
//! frame for frame, whatever is capturing them. Each frame is a pure
//! function of its number, drawn with a second timecode strip right under
//! `pace-beacon`'s carrying that number, so a frame grabbed off a
//! viewer's display can be scored against the exact picture the host
//! showed (`--render`).
//!
//! Scenes, from pictures made by `scripts/versus-assets.py`:
//!
//! - `typing`: a still page of text with characters appearing one at a
//!   time, eight a second, in a block of it: a desktop where someone types.
//! - `pauses`: the same page typed into for two seconds, then held still
//!   for four, again and again: someone who types a line and reads it.
//!   What a host does with a page that stops changing shows here.
//! - `scroll`: a long page of text scrolling up, 240 pixels a second.
//! - `motion`: a large detailed picture panning in two directions at once,
//!   so every pixel changes every frame and change detection finds nothing
//!   to skip, as in a game or a video.
//!
//! A frame's number follows the clock, not a counter, so content moves at
//! the same speed whether or not a frame was missed.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("pace-scene draws on an X display and runs on Linux only.");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main()
}

#[cfg(target_os = "linux")]
mod linux {
    use anyhow::{Context, bail};
    use clap::{Parser, ValueEnum};
    use pace_measure::{CELL_W, HEIGHT, Reading};
    use std::{
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };
    use x11rb::{
        connection::Connection,
        protocol::{
            shm::{self, ConnectionExt as _},
            xproto::{ConnectionExt as _, *},
        },
        rust_connection::RustConnection,
    };

    #[derive(Clone, Copy, PartialEq, ValueEnum)]
    enum Scene {
        Typing,
        Pauses,
        Scroll,
        Motion,
    }

    #[derive(Parser)]
    #[command(about = "Draw reproducible test content for latency and quality comparisons")]
    struct Cli {
        #[arg(long, value_enum)]
        scene: Scene,
        /// The folder `scripts/versus-assets.py` wrote for this size.
        #[arg(long)]
        assets: PathBuf,
        /// The X display to draw on (refused below :55). Not needed with
        /// --render.
        #[arg(long)]
        display: Option<String>,
        /// Frames a second for `scroll` and `motion`.
        #[arg(long, default_value_t = 60.0)]
        fps: f64,
        /// Write frame N, as the host showed it, to --out (BGRX) and exit.
        #[arg(long)]
        render: Option<u32>,
        #[arg(long)]
        out: Option<PathBuf>,
    }

    /// Characters typed a second in the `typing` and `pauses` scenes.
    const TYPING_RATE: f64 = 8.0;
    /// The `pauses` scene types for this long, then holds still this long.
    const PAUSES_TYPE: f64 = 2.0;
    const PAUSES_HOLD: f64 = 4.0;
    /// Pixels a frame the `scroll` scene moves, at 60 frames a second.
    const SCROLL_STEP: usize = 4;
    /// Pixels a frame the `motion` scene pans across and down.
    const PAN: (usize, usize) = (7, 3);

    /// A BGRX picture.
    struct Picture {
        width: usize,
        height: usize,
        pixels: Vec<u8>,
    }

    impl Picture {
        fn load(dir: &Path, name: &str) -> anyhow::Result<Self> {
            let size = std::fs::read_to_string(dir.join(format!("{name}.size")))
                .with_context(|| format!("no {name}.size in {}", dir.display()))?;
            let (w, h) = size.trim().split_once('x').context("size must be WxH")?;
            let (width, height): (usize, usize) = (w.parse()?, h.parse()?);
            let pixels = std::fs::read(dir.join(format!("{name}.bgra")))?;
            if pixels.len() != width * height * 4 {
                bail!("{name}.bgra is not {width}x{height}");
            }
            Ok(Self {
                width,
                height,
                pixels,
            })
        }
    }

    /// The `typing` scene's grid: where the typed characters go.
    struct Grid {
        x: usize,
        y: usize,
        cell_w: usize,
        cell_h: usize,
        cols: usize,
        rows: usize,
    }

    struct Content {
        scene: Scene,
        width: usize,
        height: usize,
        source: Picture,
        blank: Option<Picture>,
        grid: Option<Grid>,
    }

    impl Content {
        fn load(scene: Scene, dir: &Path) -> anyhow::Result<Self> {
            let screen = std::fs::read_to_string(dir.join("screen.size"))?;
            let (w, h) = screen.trim().split_once('x').context("WxH")?;
            let (width, height) = (w.parse()?, h.parse()?);
            let (source, blank, grid) = match scene {
                Scene::Motion => (Picture::load(dir, "motion")?, None, None),
                Scene::Scroll => (Picture::load(dir, "scroll")?, None, None),
                Scene::Typing | Scene::Pauses => {
                    let g: Vec<usize> = std::fs::read_to_string(dir.join("typing.grid"))?
                        .split_whitespace()
                        .map(|n| n.parse())
                        .collect::<Result<_, _>>()?;
                    let [x, y, cell_w, cell_h, cols, rows] = g[..] else {
                        bail!("typing.grid needs six numbers");
                    };
                    (
                        Picture::load(dir, "typing_full")?,
                        Some(Picture::load(dir, "typing_blank")?),
                        Some(Grid {
                            x,
                            y,
                            cell_w,
                            cell_h,
                            cols,
                            rows,
                        }),
                    )
                }
            };
            Ok(Self {
                scene,
                width,
                height,
                source,
                blank,
                grid,
            })
        }

        /// The frame number at `elapsed` seconds.
        fn frame_at(&self, elapsed: f64, fps: f64) -> u32 {
            match self.scene {
                Scene::Typing => (elapsed * TYPING_RATE) as u32,
                Scene::Pauses => (typing_time(elapsed) * TYPING_RATE) as u32,
                _ => (elapsed * fps) as u32,
            }
        }

        /// Whether the page types (rather than shows) frame by frame.
        fn typed(&self) -> bool {
            matches!(self.scene, Scene::Typing | Scene::Pauses)
        }

        fn cells(&self) -> usize {
            self.grid.as_ref().map(|g| g.cols * g.rows).unwrap_or(0)
        }

        /// Copies the rectangle of a typed character from the full page.
        fn cell_rect(&self, n: usize) -> (usize, usize, usize, usize) {
            let g = self.grid.as_ref().unwrap();
            let n = n % self.cells();
            (
                g.x + (n % g.cols) * g.cell_w,
                g.y + (n / g.cols) * g.cell_h,
                g.cell_w,
                g.cell_h,
            )
        }

        /// Draws frame `n` into `out` (width x height BGRX).
        fn render(&self, n: u32, out: &mut [u8]) {
            let (w, h) = (self.width, self.height);
            let src = &self.source;
            match self.scene {
                Scene::Motion => {
                    let ox = (n as usize * PAN.0) % src.width;
                    let oy = (n as usize * PAN.1) % src.height;
                    for y in 0..h {
                        let sy = (y + oy) % src.height;
                        let row = &src.pixels[sy * src.width * 4..(sy + 1) * src.width * 4];
                        let dst = &mut out[y * w * 4..(y + 1) * w * 4];
                        let mut x = 0;
                        while x < w {
                            let sx = (x + ox) % src.width;
                            let run = (src.width - sx).min(w - x);
                            dst[x * 4..(x + run) * 4].copy_from_slice(&row[sx * 4..(sx + run) * 4]);
                            x += run;
                        }
                    }
                }
                Scene::Scroll => {
                    let off = (n as usize * SCROLL_STEP) % src.height;
                    for y in 0..h {
                        let sy = (y + off) % src.height;
                        out[y * w * 4..(y + 1) * w * 4]
                            .copy_from_slice(&src.pixels[sy * w * 4..(sy + 1) * w * 4]);
                    }
                }
                Scene::Typing | Scene::Pauses => {
                    out.copy_from_slice(&self.blank.as_ref().unwrap().pixels);
                    let typed = n as usize % (self.cells() + 1);
                    for c in 0..typed {
                        self.copy_cell(c, out);
                    }
                }
            }
            draw_id(n, out, w);
        }

        fn copy_cell(&self, c: usize, out: &mut [u8]) {
            let (x, y, cw, ch) = self.cell_rect(c);
            for row in y..y + ch {
                let at = (row * self.width + x) * 4;
                out[at..at + cw * 4].copy_from_slice(&self.source.pixels[at..at + cw * 4]);
            }
        }
    }

    /// Seconds of typing done `elapsed` seconds into the `pauses` scene.
    fn typing_time(elapsed: f64) -> f64 {
        let cycle = PAUSES_TYPE + PAUSES_HOLD;
        (elapsed / cycle).floor() * PAUSES_TYPE + (elapsed % cycle).min(PAUSES_TYPE)
    }

    /// When, in seconds into the `pauses` scene, `typed` seconds of typing
    /// are done.
    fn typed_by(typed: f64) -> f64 {
        let cycles = (typed / PAUSES_TYPE).floor();
        let rest = typed - cycles * PAUSES_TYPE;
        if rest == 0.0 && cycles > 0.0 {
            // The end of a burst: the hold before it comes first.
            (cycles - 1.0) * (PAUSES_TYPE + PAUSES_HOLD) + PAUSES_TYPE
        } else {
            cycles * (PAUSES_TYPE + PAUSES_HOLD) + rest
        }
    }

    /// The frame number as a strip, right under the beacon's.
    fn draw_id(n: u32, out: &mut [u8], width: usize) {
        let cells = Reading {
            time_ms: n,
            toggle: false,
        }
        .cells();
        for (i, on) in cells.iter().enumerate() {
            let v = if *on { 0xFF } else { 0x00 };
            for y in HEIGHT..2 * HEIGHT {
                for x in i * CELL_W..(i + 1) * CELL_W {
                    let p = (y * width + x) * 4;
                    out[p..p + 3].fill(v);
                    out[p + 3] = 0xFF;
                }
            }
        }
    }

    pub fn main() -> anyhow::Result<()> {
        let cli = Cli::parse();
        let content = Content::load(cli.scene, &cli.assets)?;
        let (w, h) = (content.width, content.height);

        if let Some(n) = cli.render {
            let mut out = vec![0u8; w * h * 4];
            content.render(n, &mut out);
            std::fs::write(cli.out.as_ref().context("--render needs --out")?, out)?;
            return Ok(());
        }

        let display = cli.display.context("--display is needed to draw")?;
        let number: u32 = display
            .trim_start_matches(':')
            .split('.')
            .next()
            .and_then(|n| n.parse().ok())
            .context("--display must look like :400")?;
        if number < 55 {
            bail!("refusing display :{number}: below :55 may be a live session");
        }
        let (conn, screen_num) = RustConnection::connect(Some(&display))?;
        let screen = conn.setup().roots[screen_num].clone();
        if (
            screen.width_in_pixels as usize,
            screen.height_in_pixels as usize,
        ) != (w, h)
        {
            bail!(
                "the display is {}x{}, the assets {w}x{h}",
                screen.width_in_pixels,
                screen.height_in_pixels
            );
        }

        // An empty cursor, so a host that draws the pointer into its
        // pictures draws nothing over the content.
        let (window, gc, blank, cursor) = (
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
            conn.generate_id()?,
        );
        conn.create_pixmap(1, blank, screen.root, 1, 1)?;
        conn.create_cursor(cursor, blank, blank, 0, 0, 0, 0, 0, 0, 0, 0)?;
        conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            screen.root,
            0,
            0,
            w as u16,
            h as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(screen.black_pixel)
                .override_redirect(1)
                .cursor(cursor),
        )?;
        conn.change_window_attributes(
            screen.root,
            &ChangeWindowAttributesAux::new().cursor(cursor),
        )?;
        conn.create_gc(gc, window, &CreateGCAux::new())?;
        conn.map_window(window)?;
        // Below everything mapped later (the beacon raises itself anyway).
        conn.configure_window(
            window,
            &ConfigureWindowAux::new().stack_mode(StackMode::BELOW),
        )?;
        conn.flush()?;

        // The frame lives in shared memory the X server reads from.
        let len = w * h * 4;
        // SAFETY: plain SysV shared memory calls; results are checked.
        let (shmid, addr) = unsafe {
            let shmid = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
            if shmid < 0 {
                bail!("shmget: {}", std::io::Error::last_os_error());
            }
            let addr = libc::shmat(shmid, std::ptr::null(), 0);
            if addr as isize == -1 {
                bail!("shmat: {}", std::io::Error::last_os_error());
            }
            (shmid, addr as *mut u8)
        };
        let seg: shm::Seg = conn.generate_id()?;
        conn.shm_attach(seg, shmid as u32, true)?.check()?;
        // SAFETY: the segment made above; removed once both sides detach.
        unsafe { libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut()) };
        // SAFETY: `len` bytes mapped above, alive for the whole program;
        // the server reads them only during a put that is waited for.
        let frame = unsafe { std::slice::from_raw_parts_mut(addr, len) };

        let put = |x: usize, y: usize, rw: usize, rh: usize| -> anyhow::Result<()> {
            conn.shm_put_image(
                window,
                gc,
                w as u16,
                h as u16,
                x as u16,
                y as u16,
                rw as u16,
                rh as u16,
                x as i16,
                y as i16,
                screen.root_depth,
                ImageFormat::Z_PIXMAP.into(),
                false,
                seg,
                0,
            )?;
            Ok(())
        };
        let strip_w = pace_measure::WIDTH;

        let start = Instant::now();
        let mut shown: Option<u32> = None;
        loop {
            let n = content.frame_at(start.elapsed().as_secs_f64(), cli.fps);
            if shown != Some(n) {
                let incremental = content.typed()
                    && shown.is_some_and(|s| {
                        n == s + 1 && !(n as usize).is_multiple_of(content.cells() + 1)
                    });
                if incremental {
                    // One more character: update its cell and the strip,
                    // together, so no grab sees one without the other.
                    let c = n as usize % (content.cells() + 1) - 1;
                    content.copy_cell(c, frame);
                    draw_id(n, frame, w);
                    let (x, y, cw, ch) = content.cell_rect(c);
                    conn.grab_server()?;
                    put(x, y, cw, ch)?;
                    put(0, HEIGHT, strip_w, HEIGHT)?;
                    conn.ungrab_server()?;
                } else {
                    content.render(n, frame);
                    put(0, 0, w, h)?;
                }
                // The server has read the segment once this returns.
                conn.get_input_focus()?.reply()?;
                shown = Some(n);
            }
            let next = match content.scene {
                Scene::Typing => (n + 1) as f64 / TYPING_RATE,
                Scene::Pauses => typed_by((n + 1) as f64 / TYPING_RATE),
                _ => (n + 1) as f64 / cli.fps,
            };
            let wait = Duration::from_secs_f64(next).saturating_sub(start.elapsed());
            std::thread::sleep(wait.min(Duration::from_millis(50)));
        }
    }
}
