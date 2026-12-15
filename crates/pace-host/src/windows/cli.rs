//! pace-host's test commands on Windows: each platform piece on its own,
//! run in the signed-in user's session. See docs/windows.md.

use super::{
    capture::{Backend, WinCapture},
    convert::{rgba_to_bgra, write_bmp},
    cursor::{CursorWatcher, pointer_position},
    input::{WinInput, primary_screen},
    scancode::us_key_for_char,
};
use crate::platform::{InputInjector, PointerWatcher, ScreenCapture, desktop_to_pointer};
use anyhow::Context;
use clap::Subcommand;
use pace_protocol::{control::Control, input::InputEvent};
use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Subcommand)]
#[allow(
    clippy::enum_variant_names,
    reason = "the names are the commands, and they are all tests"
)]
pub enum TestCommand {
    /// Test: capture the screen for a while, report per-frame timings, and
    /// save the last whole frame as a BMP.
    CaptureTest {
        #[arg(long, default_value_t = 300)]
        frames: u32,
        /// Frames a second to pace the test at.
        #[arg(long, default_value_t = 60)]
        fps: u32,
        /// Use GDI instead of Desktop Duplication.
        #[arg(long)]
        gdi: bool,
        /// Grab the whole screen every frame instead of only what changed.
        #[arg(long)]
        full: bool,
        #[arg(long, default_value = "capture.bmp")]
        out: PathBuf,
    },
    /// Test: click at a point and type a scripted line through every kind
    /// of input event, then show that no key is left held.
    InputTest {
        /// Where to click, in screen pixels as X,Y. Defaults to the middle
        /// of the primary screen.
        #[arg(long)]
        at: Option<String>,
        /// Typed with key presses, Shift included, as a US keyboard would.
        #[arg(long, default_value = "Hello, World! (1+2=3) ~ok?")]
        keys: String,
        /// Typed as text, as a phone's keyboard sends it.
        #[arg(long, default_value = " Unicode: é ✓ 😀 ñ✓é😀 done")]
        text: String,
    },
    /// Test: save the pointer's image as a BMP and print its size and hot
    /// spot.
    CursorTest {
        /// Move the pointer here first, in screen pixels as X,Y.
        #[arg(long)]
        at: Option<String>,
        #[arg(long, default_value = "cursor.bmp")]
        out: PathBuf,
        /// Then report each change of shape for this many seconds.
        #[arg(long, default_value_t = 0)]
        watch: u64,
    },
    /// Test: One Screen as a viewer would turn it on, keeping the monitor
    /// named (the primary by default), held for a while and put back,
    /// saying the monitors before, during and after. With `--die`, the
    /// process ends without putting anything back, as a crash would, and
    /// the watcher has to.
    OneScreenTest {
        /// The monitor kept, by device name (`\\.\DISPLAY1`).
        #[arg(long)]
        keep: Option<String>,
        /// The viewer's screen, as WxH, whose shape the kept one takes.
        #[arg(long)]
        sized: Option<String>,
        #[arg(long, default_value_t = 5)]
        seconds: u64,
        #[arg(long)]
        die: bool,
        /// First add a monitor of this size (WxH) through Pace Remote's
        /// display driver, for a computer with one monitor of its own.
        #[arg(long)]
        add: Option<String>,
    },
}

pub fn run(command: TestCommand) -> anyhow::Result<()> {
    match command {
        TestCommand::CaptureTest {
            frames,
            fps,
            gdi,
            full,
            out,
        } => capture_test(frames.max(1), fps.max(1), gdi, full, &out),
        TestCommand::InputTest { at, keys, text } => input_test(at.as_deref(), &keys, &text),
        TestCommand::CursorTest { at, out, watch } => cursor_test(at.as_deref(), &out, watch),
        TestCommand::OneScreenTest {
            keep,
            sized,
            seconds,
            die,
            add,
        } => one_screen_test(keep, sized.as_deref(), seconds, die, add.as_deref()),
    }
}

fn one_screen_test(
    keep: Option<String>,
    sized: Option<&str>,
    seconds: u64,
    die: bool,
    add: Option<&str>,
) -> anyhow::Result<()> {
    let size = |s: &str| {
        let (w, h) = s.split_once('x').context("give the size as WxH")?;
        anyhow::Ok((w.trim().parse::<u32>()?, h.trim().parse::<u32>()?))
    };
    let _added = add
        .map(|s| {
            let (width, height) = size(s)?;
            let made = crate::display::windows::Resized::make(crate::display::Fit {
                width,
                height,
                scale: 100,
            })?;
            println!("added {}", made.device);
            std::thread::sleep(std::time::Duration::from_secs(2));
            anyhow::Ok(made)
        })
        .transpose()?;
    let say = |when: &str| {
        let list: Vec<String> = super::capture::monitor_list()
            .unwrap_or_default()
            .iter()
            .map(|m| format!("{} {}x{} at {},{}", m.id, m.width, m.height, m.x, m.y))
            .collect();
        println!("{when}: {}", list.join(", "));
    };
    say("before");
    let keep = match keep {
        Some(keep) => keep,
        None => super::capture::monitor_list()?
            .into_iter()
            .find(|m| m.primary)
            .map(|m| m.id)
            .context("no primary monitor")?,
    };
    let sized = sized.map(size).transpose()?;
    let (one, note) = crate::display::windows::one_screen(&keep, sized)?;
    println!("kept {keep}; sized: {note:?}");
    std::thread::sleep(std::time::Duration::from_secs(1));
    say("during");
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    if die {
        println!("ending without putting anything back");
        std::process::abort();
    }
    drop(one);
    std::thread::sleep(std::time::Duration::from_secs(1));
    say("after");
    Ok(())
}

fn parse_point(s: &str) -> anyhow::Result<(i32, i32)> {
    let (x, y) = s
        .split_once(',')
        .context("give the point as X,Y, for example 960,540")?;
    Ok((x.trim().parse()?, y.trim().parse()?))
}

fn save_bmp(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[u8],
    stride: usize,
    alpha: bool,
) -> anyhow::Result<()> {
    let mut file = BufWriter::new(
        File::create(path).with_context(|| format!("cannot write {}", path.display()))?,
    );
    write_bmp(&mut file, width, height, pixels, stride, alpha)?;
    Ok(())
}

fn report(name: &str, v: &mut [f32]) {
    if v.is_empty() {
        println!("{name:<24} no samples");
        return;
    }
    v.sort_by(f32::total_cmp);
    let at = |q: f32| v[((v.len() - 1) as f32 * q) as usize];
    println!(
        "{name:<24} mean {:6.2}  p50 {:6.2}  p99 {:6.2}  max {:6.2} ms  ({} samples)",
        v.iter().sum::<f32>() / v.len() as f32,
        at(0.5),
        at(0.99),
        v[v.len() - 1],
        v.len()
    );
}

fn capture_test(frames: u32, fps: u32, gdi: bool, full: bool, out: &Path) -> anyhow::Result<()> {
    let mut capture = if gdi {
        WinCapture::open_backend(Backend::Gdi)?
    } else {
        WinCapture::open()?
    };
    let area = capture.area();
    println!(
        "{}: {}x{} at ({}, {}) on the desktop",
        capture.backend(),
        area.width,
        area.height,
        area.left,
        area.top
    );

    let started = Instant::now();
    capture.grab_all()?;
    println!(
        "first whole-screen grab: {:.2} ms",
        started.elapsed().as_secs_f32() * 1000.0
    );

    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    let (mut all, mut changed_only, mut reads) = (Vec::new(), Vec::new(), Vec::new());
    let (mut pixels, mut changed_frames) = (0u64, 0u32);
    let run = Instant::now();
    let mut next = Instant::now();
    capture.take_read_time();
    for _ in 0..frames {
        next += interval;
        capture.wait_for_change(next)?;
        let t = Instant::now();
        let area = if full {
            Some(capture.grab_all()?.rect.area())
        } else {
            capture.grab_changed()?.map(|g| g.rect.area())
        };
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        let read = capture.take_read_time().as_secs_f32() * 1000.0;
        all.push(ms);
        if read > 0.0 {
            reads.push(read);
        }
        if let Some(area) = area {
            changed_only.push(ms);
            pixels += area;
            changed_frames += 1;
        }
        let now = Instant::now();
        if now < next {
            std::thread::sleep(next - now);
        }
    }
    let elapsed = run.elapsed().as_secs_f32();
    let screen = capture.width() as u64 * capture.height() as u64;
    println!(
        "{frames} frames in {elapsed:.2} s ({:.1} a second); {changed_frames} had changes; \
         {:.1}% of the screen grabbed per frame, {:.1}% per changed frame",
        frames as f32 / elapsed,
        pixels as f64 * 100.0 / (screen * frames as u64) as f64,
        if changed_frames > 0 {
            pixels as f64 * 100.0 / (screen * changed_frames as u64) as f64
        } else {
            0.0
        },
    );
    report("read new images", &mut reads);
    report("grab, every frame", &mut all);
    report("grab, changed frames", &mut changed_only);

    let t = Instant::now();
    let grab = capture.grab_all()?;
    let full_ms = t.elapsed().as_secs_f32() * 1000.0;
    save_bmp(
        out,
        grab.rect.width,
        grab.rect.height,
        grab.pixels,
        grab.stride,
        false,
    )?;
    println!(
        "last whole-screen grab: {full_ms:.2} ms; saved {}x{} to {}",
        grab.rect.width,
        grab.rect.height,
        out.display()
    );
    Ok(())
}

fn input_test(at: Option<&str>, keys: &str, text: &str) -> anyhow::Result<()> {
    let screen = primary_screen();
    let (x, y) = match at {
        Some(at) => parse_point(at)?,
        None => (
            screen.left + screen.width as i32 / 2,
            screen.top + screen.height as i32 / 2,
        ),
    };
    let mut input = WinInput::open(screen)?;
    let step = |input: &mut WinInput, events: &[InputEvent]| -> anyhow::Result<()> {
        for e in events {
            input.apply(e)?;
        }
        input.flush()?;
        std::thread::sleep(Duration::from_millis(40));
        Ok(())
    };
    let key = |usage: u16, down: bool| InputEvent::Key { usage, down };
    let (wx, wy) = desktop_to_pointer(x, y, screen);
    println!(
        "screen {}x{}; moving to ({x}, {y}), wire position ({wx}, {wy})",
        screen.width, screen.height
    );
    step(&mut input, &[InputEvent::PointerAbs { x: wx, y: wy }])?;
    println!("pointer is at {:?}", pointer_position()?);
    step(&mut input, &[InputEvent::PointerRel { dx: 10, dy: 10 }])?;
    println!("after moving by (10, 10): {:?}", pointer_position()?);
    step(&mut input, &[InputEvent::PointerAbs { x: wx, y: wy }])?;
    println!("back at {:?}", pointer_position()?);

    // The other buttons and the wheel first: a middle click starts
    // autoscrolling in many editors, which swallows keys until the next
    // click, so the left click that focuses the text comes last.
    println!(
        "the wheel down, up, right and left; middle, back and forward clicks; then a left click"
    );
    for e in [
        InputEvent::Wheel { dx: 0, dy: -120 },
        InputEvent::Wheel { dx: 0, dy: 120 },
        InputEvent::Wheel { dx: 120, dy: 0 },
        InputEvent::Wheel { dx: -120, dy: 0 },
    ] {
        step(&mut input, &[e])?;
    }
    for button in [2, 4, 5, 1] {
        step(
            &mut input,
            &[
                InputEvent::Button { button, down: true },
                InputEvent::Button {
                    button,
                    down: false,
                },
            ],
        )?;
        std::thread::sleep(Duration::from_millis(200));
    }

    // Ctrl+End: to the end of the document, so the test appends.
    step(
        &mut input,
        &[
            key(0xE0, true),
            key(0x4D, true),
            key(0x4D, false),
            key(0xE0, false),
        ],
    )?;
    println!("typing with key presses: {keys:?}");
    for c in keys.chars() {
        let Some((usage, shift)) = us_key_for_char(c) else {
            println!("  (no US key for {c:?}; skipped)");
            continue;
        };
        let mut events = Vec::new();
        if shift {
            events.push(key(0xE1, true));
        }
        events.extend([key(usage, true), key(usage, false)]);
        if shift {
            events.push(key(0xE1, false));
        }
        step(&mut input, &events)?;
    }
    println!("typing as text: {text:?}");
    step(&mut input, &[InputEvent::Text(text.to_owned())])?;
    step(&mut input, &[key(0x28, true), key(0x28, false)])?;

    // A session that drops with Shift held: press it, type a letter, and
    // let release_all clean up. What follows must come out lowercase.
    println!("holding both Shift keys, typing 'a', then releasing everything");
    step(
        &mut input,
        &[
            key(0xE5, true),
            key(0xE1, true),
            key(0x04, true),
            key(0x04, false),
        ],
    )?;
    println!("Shift held before release: {}", shift_held());
    input.release_all();
    std::thread::sleep(Duration::from_millis(40));
    println!("Shift held after release:  {}", shift_held());
    for usage in [0x05, 0x06] {
        step(&mut input, &[key(usage, true), key(usage, false)])?;
    }
    println!("typed 'b' and 'c' after the release; Notepad should show \"Abc\" on the last line");
    Ok(())
}

/// Whether Windows thinks either Shift key is down right now.
fn shift_held() -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};
    // SAFETY: a plain state query.
    unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000 != 0 }
}

fn cursor_test(at: Option<&str>, out: &Path, watch: u64) -> anyhow::Result<()> {
    if let Some(at) = at {
        let (x, y) = parse_point(at)?;
        let screen = primary_screen();
        let mut input = WinInput::open(screen)?;
        // Move next to the point first, then onto it, so the window under
        // it sees the pointer arrive and sets its cursor.
        for (dx, wait) in [(-3, 50), (0, 300)] {
            let (x, y) = desktop_to_pointer(x + dx, y, screen);
            input.apply(&InputEvent::PointerAbs { x, y })?;
            input.flush()?;
            std::thread::sleep(Duration::from_millis(wait));
        }
    }
    let watcher = CursorWatcher::open()?;
    let image = watcher
        .image()?
        .context("the pointer has no image that can be read")?;
    let Control::Cursor {
        width,
        height,
        hot_x,
        hot_y,
        rgba,
    } = &image.message
    else {
        unreachable!("the watcher only makes cursor messages");
    };
    println!(
        "pointer at {:?}: {:?}, {width}x{height}, hot spot ({hot_x}, {hot_y})",
        image.position, image.kind
    );
    let opaque = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255)
        .count();
    let partial = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] != 0 && p[3] != 255)
        .count();
    println!("{opaque} opaque and {partial} partly transparent pixels");
    save_bmp(
        out,
        *width as u32,
        *height as u32,
        &rgba_to_bgra(rgba),
        *width as usize * 4,
        true,
    )?;
    println!("saved to {}", out.display());

    if watch > 0 {
        // Through the same watcher a session uses: the shape now, then
        // each change, as the messages the viewer gets.
        println!("watching for {watch} s");
        let stop = Arc::new(AtomicBool::new(false));
        let timer = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(watch));
            timer.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        watcher.watch(&stop, |message| {
            if let Control::Cursor {
                width,
                height,
                hot_x,
                hot_y,
                rgba,
            } = &message
            {
                let shown = rgba.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count();
                println!(
                    "{:6.2} s: {width}x{height}, hot spot ({hot_x}, {hot_y}), {shown} visible pixels",
                    started.elapsed().as_secs_f32()
                );
            }
            true
        })?;
    }
    Ok(())
}
