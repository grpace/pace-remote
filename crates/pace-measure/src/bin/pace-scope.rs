//! Reads `pace-beacon`'s timecode off an X display from outside any
//! viewer, so two products can be measured by the same instrument: the
//! host's display shows the time it drew, the viewer's display shows the
//! same strip some time later, and this program, grabbing a small region
//! of the viewer's display several hundred times a second, writes down
//! when each new timecode appeared there. Both displays are on one
//! machine, so one clock serves both ends.
//!
//! It can also click the beacon through the viewer (XTest on the viewer's
//! display) and note when the beacon's toggle cell flips there, and save
//! whole frames from the viewer's display for picture-quality scores. A
//! frame's content is named by the second strip `pace-scene` draws under
//! the beacon: the scene's frame number.
//!
//! Output, one line per event, comma separated (`--out`):
//!
//! - `f,<request ms>,<reply ms>,<beacon ms>,<scene frame or ->,<toggle>`:
//!   the strip changed. Times are Unix milliseconds with a fraction; the
//!   region was copied by the X server somewhere between the request and
//!   the reply.
//! - `c,<ms>`: a click was sent.
//! - `d,<ms>,<scene frame>,<file>`: a whole frame was saved.
//! - `g,<grabs>,<seconds>,<p50 gap us>,<p99 gap us>,<max gap us>`: at the
//!   end, how often the region was read.
//! - `at,<x>,<y>`: where the strip was found.
//! - `lost,<ms>` / `found,<ms>`: the strip left the display, or came back.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("pace-scope reads an X display and runs on Linux only.");
    std::process::exit(1);
}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    linux::main()
}

#[cfg(target_os = "linux")]
mod linux {
    use anyhow::{Context, bail};
    use clap::Parser;
    use pace_measure::{CELL_H, CELL_W, HEIGHT, Reading, TOGGLE_CELL, WIDTH};
    use std::{
        io::Write,
        path::PathBuf,
        sync::{
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use x11rb::{
        connection::Connection,
        protocol::{
            shm::{self, ConnectionExt as _},
            xproto::{ImageFormat, Window},
            xtest::ConnectionExt as _,
        },
        rust_connection::RustConnection,
    };

    #[derive(Parser)]
    #[command(about = "Read the latency timecode off any X display, from outside the viewer")]
    struct Cli {
        /// The viewer's X display. Displays below :55 are refused: they may
        /// be someone's live session.
        #[arg(long)]
        display: String,
        /// Where the strip's top-left corner is on the display, as X,Y. By
        /// default the whole display is searched until it turns up.
        #[arg(long, value_parser = parse_xy)]
        at: Option<(i16, i16)>,
        /// Stop after this many seconds.
        #[arg(long, default_value_t = 15.0)]
        seconds: f64,
        /// Time between grabs, in microseconds. Each grab is a small
        /// region, so a few hundred microseconds is cheap.
        #[arg(long, default_value_t = 500)]
        interval_us: u64,
        /// Event log (see the program's documentation).
        #[arg(long)]
        out: PathBuf,
        /// Click the beacon's toggle cell through the viewer this often,
        /// in milliseconds (XTest on this display).
        #[arg(long)]
        click_every_ms: Option<u64>,
        /// Save a whole frame of the display this often, in milliseconds,
        /// into --dump-dir, named by the scene frame it shows.
        #[arg(long)]
        dump_every_ms: Option<u64>,
        #[arg(long)]
        dump_dir: Option<PathBuf>,
        /// Save frames only in these moments, as PERIOD:FROM:LEN in
        /// milliseconds: while the Unix time in ms, modulo PERIOD, is at
        /// least FROM and below FROM + LEN. With `pace-relay`'s
        /// `flap_every` and `flap_for`, "3000:150:500" is the half second
        /// after each outage.
        #[arg(long, value_parser = parse_window)]
        dump_window: Option<(u64, u64, u64)>,
    }

    fn parse_window(text: &str) -> Result<(u64, u64, u64), String> {
        let parts: Vec<u64> = text
            .split(':')
            .map(|p| p.trim().parse().map_err(|_| "expected PERIOD:FROM:LEN"))
            .collect::<Result<_, _>>()?;
        match parts[..] {
            [period, from, len] if period > 0 => Ok((period, from, len)),
            _ => Err("expected PERIOD:FROM:LEN".into()),
        }
    }

    /// Whether frames may be saved now (`--dump-window`).
    fn in_window(window: Option<(u64, u64, u64)>) -> bool {
        let Some((period, from, len)) = window else {
            return true;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        (from..from + len).contains(&(now % period))
    }

    fn parse_xy(text: &str) -> Result<(i16, i16), String> {
        let (x, y) = text.split_once(',').ok_or("expected X,Y")?;
        Ok((
            x.trim().parse().map_err(|_| "bad X")?,
            y.trim().parse().map_err(|_| "bad Y")?,
        ))
    }

    /// Set by SIGTERM or SIGINT: finish the log and stop.
    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    fn unix_ms() -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs_f64() * 1000.0)
            .unwrap_or(0.0)
    }

    /// A shared memory segment the X server writes grabs into.
    struct Shared {
        seg: shm::Seg,
        addr: *mut u8,
        len: usize,
    }

    impl Shared {
        fn new(conn: &RustConnection, len: usize) -> anyhow::Result<Self> {
            // SAFETY: plain SysV shared memory calls; results are checked.
            let (shmid, addr) = unsafe {
                let shmid = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
                if shmid < 0 {
                    bail!("shmget: {}", std::io::Error::last_os_error());
                }
                let addr = libc::shmat(shmid, std::ptr::null(), 0);
                if addr as isize == -1 {
                    let e = std::io::Error::last_os_error();
                    libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
                    bail!("shmat: {e}");
                }
                (shmid, addr as *mut u8)
            };
            let seg = conn.generate_id()?;
            let attached = conn
                .shm_attach(seg, shmid as u32, false)
                .map_err(anyhow::Error::from)
                .and_then(|c| c.check().map_err(anyhow::Error::from));
            // SAFETY: shmid is the segment made above; it goes away once
            // both sides detach, even if this process is killed.
            unsafe { libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut()) };
            if let Err(e) = attached {
                // SAFETY: addr is the mapping made above.
                unsafe { libc::shmdt(addr.cast()) };
                return Err(e.context("the X server could not attach shared memory"));
            }
            Ok(Self { seg, addr, len })
        }

        fn bytes(&self) -> &[u8] {
            // SAFETY: the mapping is `len` bytes and lives as long as self;
            // the X server writes it only during a get_image this program
            // waits for, never while the slice is read.
            unsafe { std::slice::from_raw_parts(self.addr, self.len) }
        }

        /// Copies a region of the root into the segment. Returns the times
        /// the request left and the reply came back.
        fn grab(
            &self,
            conn: &RustConnection,
            root: Window,
            (x, y, w, h): (i16, i16, u16, u16),
        ) -> anyhow::Result<(f64, f64)> {
            let sent = unix_ms();
            conn.shm_get_image(
                root,
                x,
                y,
                w,
                h,
                !0,
                ImageFormat::Z_PIXMAP.into(),
                self.seg,
                0,
            )?
            .reply()?;
            Ok((sent, unix_ms()))
        }
    }

    /// Reads a strip whose top-left is at (`x`, `y`) of a BGRX picture
    /// `width` pixels wide. Green carries the brightness of a black and
    /// white strip as well as any channel.
    fn read_at(pixels: &[u8], width: usize, height: usize, x: usize, y: usize) -> Option<Reading> {
        if x + WIDTH > width || y + HEIGHT > height {
            return None;
        }
        Reading::from_samples(WIDTH, HEIGHT, |sx, sy| {
            pixels[((y + sy) * width + x + sx) * 4 + 1]
        })
    }

    /// Searches a whole frame for the strip.
    fn locate(pixels: &[u8], width: usize, height: usize) -> Option<(usize, usize)> {
        let px = |x: usize, y: usize| pixels[(y * width + x) * 4 + 1];
        for y in 0..height.saturating_sub(HEIGHT) {
            for x in 0..width.saturating_sub(WIDTH) {
                // The first cell white and the second black, at their
                // centers, before reading the whole strip.
                if px(x + CELL_W / 2, y + CELL_H / 2) >= 160
                    && px(x + CELL_W + CELL_W / 2, y + CELL_H / 2) <= 80
                    && read_at(pixels, width, height, x, y).is_some()
                {
                    return Some((x, y));
                }
            }
        }
        None
    }

    pub fn main() -> anyhow::Result<()> {
        let cli = Cli::parse();
        let number: u32 = cli
            .display
            .trim_start_matches(':')
            .split('.')
            .next()
            .and_then(|n| n.parse().ok())
            .context("--display must look like :400")?;
        if number < 55 {
            bail!("refusing display :{number}: below :55 may be a live session");
        }
        let (conn, screen_num) = RustConnection::connect(Some(&cli.display))
            .with_context(|| format!("cannot open display {}", cli.display))?;
        let screen = &conn.setup().roots[screen_num];
        let (root, sw, sh) = (
            screen.root,
            screen.width_in_pixels as usize,
            screen.height_in_pixels as usize,
        );
        let full = Shared::new(&conn, sw * sh * 4)?;
        // The rows the reader samples: the beacon's centers (rows 14 to 17)
        // and, right under it, the scene's (46 to 49).
        const TOP: usize = CELL_H / 2 - 2;
        const ROWS: usize = HEIGHT + 4;
        let small = Shared::new(&conn, WIDTH * ROWS * 4)?;

        let mut out = std::io::BufWriter::new(
            std::fs::File::create(&cli.out).context("cannot create --out")?,
        );
        let (dump_tx, dump_rx) = mpsc::channel::<(u32, Vec<u8>)>();
        let writer = cli.dump_dir.clone().map(|dir| {
            std::thread::spawn(move || {
                let _ = std::fs::create_dir_all(&dir);
                for (id, frame) in dump_rx {
                    let _ = std::fs::write(dir.join(format!("{id:08}.bgra")), frame);
                }
            })
        });

        let start = Instant::now();
        let end = start + Duration::from_secs_f64(cli.seconds);
        let interval = Duration::from_micros(cli.interval_us);
        let mut at = cli.at.map(|(x, y)| (x as usize, y as usize));
        let mut last: Option<(u32, Option<u32>, bool)> = None;
        let mut gaps: Vec<u32> = Vec::with_capacity(200_000);
        let mut previous_grab: Option<Instant> = None;
        let mut next_click = cli
            .click_every_ms
            .map(|ms| start + Duration::from_millis(ms.max(1000)));
        let mut next_dump = cli.dump_every_ms.map(|_| start);
        let mut last_dump: Option<u32> = None;
        let mut next_search = start;
        let mut missing_since: Option<f64> = None;
        let mut misses = 0u32;

        // SAFETY: the handler only stores to an atomic, which is
        // async-signal-safe.
        unsafe {
            libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
            libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        }
        let mut flushed_first = false;
        while Instant::now() < end && !STOP.load(Ordering::Relaxed) {
            let tick = Instant::now();
            if let Some(g) = previous_grab {
                gaps.push(tick.duration_since(g).as_micros() as u32);
            }
            previous_grab = Some(tick);

            let Some((x, y)) = at else {
                // Search the whole display, no more than 20 times a second.
                if tick >= next_search {
                    let (_, reply) = full.grab(&conn, root, (0, 0, sw as u16, sh as u16))?;
                    if let Some(found) = locate(full.bytes(), sw, sh) {
                        writeln!(out, "at,{},{}", found.0, found.1)?;
                        writeln!(out, "found,{reply:.3}")?;
                        at = Some(found);
                        continue;
                    }
                    next_search = tick + Duration::from_millis(50);
                }
                std::thread::sleep(interval);
                continue;
            };

            if next_dump.is_some_and(|t| tick >= t) && in_window(cli.dump_window) {
                next_dump = Some(tick + Duration::from_millis(cli.dump_every_ms.unwrap()));
                let (_, reply) = full.grab(&conn, root, (0, 0, sw as u16, sh as u16))?;
                let id = read_at(full.bytes(), sw, sh, x, y + HEIGHT).map(|r| r.time_ms);
                if let Some(id) = id
                    && last_dump != Some(id)
                {
                    last_dump = Some(id);
                    writeln!(out, "d,{reply:.3},{id},{id:08}.bgra")?;
                    let _ = dump_tx.send((id, full.bytes().to_vec()));
                }
                // The full grab is a gap in the fast ones: start over.
                previous_grab = None;
                continue;
            }

            let w = WIDTH.min(sw - x);
            let rows = ROWS.min(sh.saturating_sub(y + TOP));
            let (sent, reply) = small.grab(
                &conn,
                root,
                ((x) as i16, (y + TOP) as i16, w as u16, rows as u16),
            )?;
            // The small grab holds rows TOP.. of the strip pair; give the
            // reader the rows it samples at their own offsets.
            let px = small.bytes();
            let sample = |row0: usize| {
                Reading::from_samples(WIDTH, HEIGHT, |sx, sy| {
                    let r = row0 + sy;
                    if r < TOP || r - TOP >= rows || sx >= w {
                        return 128;
                    }
                    px[((r - TOP) * w + sx) * 4 + 1]
                })
            };
            match sample(0) {
                Some(beacon) => {
                    if let Some(since) = missing_since.take() {
                        writeln!(out, "found,{reply:.3},{since:.3}")?;
                    }
                    misses = 0;
                    let id = sample(HEIGHT).map(|r| r.time_ms);
                    let now = (beacon.time_ms, id, beacon.toggle);
                    if last != Some(now) {
                        last = Some(now);
                        writeln!(
                            out,
                            "f,{sent:.3},{reply:.3},{},{},{}",
                            beacon.time_ms,
                            id.map(|i| i.to_string()).unwrap_or_else(|| "-".into()),
                            beacon.toggle as u8
                        )?;
                        // Whoever waits for the first picture reads the
                        // file; later lines can wait in the buffer.
                        if !flushed_first {
                            flushed_first = true;
                            out.flush()?;
                        }
                    }
                }
                None => {
                    // A torn or covered strip reads as nothing; only a run
                    // of misses means it has gone.
                    misses += 1;
                    if misses == 200 && missing_since.is_none() {
                        missing_since = Some(reply);
                        writeln!(out, "lost,{reply:.3}")?;
                    }
                }
            }

            if let Some(t) = next_click
                && tick >= t
            {
                next_click = Some(tick + Duration::from_millis(cli.click_every_ms.unwrap()));
                // Inside the toggle cell, low and to the left, so a cursor
                // drawn there leaves the cell's center readable.
                let cx = (x + TOGGLE_CELL * CELL_W + 2) as i16;
                let cy = (y + CELL_H - 4) as i16;
                conn.xtest_fake_input(6, 0, 0, root, cx, cy, 0)?; // motion
                conn.xtest_fake_input(4, 1, 0, root, 0, 0, 0)?; // press
                conn.xtest_fake_input(5, 1, 0, root, 0, 0, 0)?; // release
                conn.sync()?;
                writeln!(out, "c,{:.3}", unix_ms())?;
            }

            let spent = tick.elapsed();
            if spent < interval {
                std::thread::sleep(interval - spent);
            }
        }

        gaps.sort_unstable();
        let pct = |p: f64| {
            gaps.get(((gaps.len() as f64 - 1.0) * p) as usize)
                .copied()
                .unwrap_or(0)
        };
        writeln!(
            out,
            "g,{},{:.3},{},{},{}",
            gaps.len() + 1,
            start.elapsed().as_secs_f64(),
            pct(0.5),
            pct(0.99),
            gaps.last().copied().unwrap_or(0)
        )?;
        out.flush()?;
        drop(dump_tx);
        if let Some(w) = writer {
            let _ = w.join();
        }
        Ok(())
    }

    trait Sync {
        fn sync(&self) -> anyhow::Result<()>;
    }

    impl Sync for RustConnection {
        fn sync(&self) -> anyhow::Result<()> {
            use x11rb::protocol::xproto::ConnectionExt as _;
            self.get_input_focus()?.reply()?;
            Ok(())
        }
    }
}
