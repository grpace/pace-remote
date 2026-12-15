//! `pace-host bench`: timing capture and encode alone, with each encoder.

use super::*;

/// What `bench` was asked to time.
pub(super) struct BenchArgs {
    pub(super) choice: Option<EncoderChoice>,
    pub(super) preset: PresetChoice,
    pub(super) codec: CodecChoice,
    pub(super) chroma: ChromaChoice,
    pub(super) frames: u32,
    pub(super) bitrate_kbps: u32,
    pub(super) full: bool,
    pub(super) pin: bool,
    pub(super) fit: Option<(u32, u32)>,
    /// Each frame waits for a change first (at once), as a session's
    /// does.
    pub(super) wait: bool,
    /// The system service's console, read from a stand-in screen of this
    /// size and DRM format, flipping at this rate.
    #[cfg(target_os = "linux")]
    pub(super) console: Option<((u32, u32), u32, u32)>,
}

/// One encoder's timings: milliseconds per frame, each stage's values
/// in the order they were measured.
#[derive(Default)]
struct Timings {
    /// Reading what changed on the screen, where the capture says
    /// (the console's).
    read: Vec<f32>,
    grab: Vec<f32>,
    upload: Vec<f32>,
    encode: Vec<f32>,
    /// Encode times of the frames that had a change: when the loop
    /// runs faster than the screen changes, the plain mean mixes in
    /// frames with nothing to encode.
    changed: Vec<f32>,
    bytes: usize,
    pixels: u64,
    /// Frames a second reached, and the processor time the loop's thread
    /// and the whole process took, in cores, while it ran paced.
    fps: f32,
    thread_cores: f32,
    process_cores: f32,
}

/// Processor time this thread, and this process, have used so far.
#[cfg(unix)]
fn cpu_now() -> (std::time::Duration, std::time::Duration) {
    let read = |clock| {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid clock and out-parameter.
        unsafe { libc::clock_gettime(clock, &mut ts) };
        std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    };
    (
        read(libc::CLOCK_THREAD_CPUTIME_ID),
        read(libc::CLOCK_PROCESS_CPUTIME_ID),
    )
}

#[cfg(not(unix))]
fn cpu_now() -> (std::time::Duration, std::time::Duration) {
    Default::default()
}

fn percentile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    sorted[((sorted.len() - 1) as f32 * q) as usize]
}

/// Captures and encodes `frames` frames as fast as it can. The first
/// frames are left out: they include the keyframe and the GPU or the
/// encoder's threads waking up.
fn time_encoder(
    capture: &mut crate::platform::Capture,
    encoder: &mut crate::encode::Encoder,
    frames: u32,
    full: bool,
    wait: bool,
    paced: bool,
) -> anyhow::Result<Timings> {
    use crate::platform::ScreenCapture;
    use std::time::{Duration, Instant};
    let warm_up = 30;
    let mut t = Timings::default();
    let mut began = None;
    for i in 0..frames + warm_up {
        if i == warm_up {
            began = Some((Instant::now(), cpu_now()));
        }
        // Paced: each frame waits for the screen to change, as a session's
        // does, so what it costs is a frame rate's worth.
        if paced {
            capture.wait_for_change(Instant::now() + Duration::from_millis(500))?;
        }
        let started = Instant::now();
        if wait {
            capture.wait_for_change(started)?;
        }
        let grabbed_rect = if full || i == 0 {
            Some(capture.grab_all()?)
        } else {
            capture.grab_changed()?
        };
        let grabbed = started.elapsed();
        let mut area = 0;
        if let Some(g) = grabbed_rect {
            area = g.rect.width as u64 * g.rect.height as u64;
            if !g.in_place() {
                encoder.upload(g.pixels, g.stride, g.rect)?;
            } else {
                encoder.touched();
            }
        }
        let len = encoder.encode(i == 0)?.data.len();
        if i >= warm_up {
            #[cfg(target_os = "linux")]
            if let crate::linux::Capture::Console(console) = capture.inner()
                && let Some(took) = console.read_took()
            {
                t.read.push(took.as_secs_f32() * 1000.0);
            }
            let (upload_us, encode_us) = encoder.last_timings();
            t.grab.push(grabbed.as_secs_f32() * 1000.0);
            t.upload.push(if area > 0 {
                upload_us as f32 / 1000.0
            } else {
                0.0
            });
            t.encode.push(encode_us as f32 / 1000.0);
            if area > 0 {
                t.changed.push(encode_us as f32 / 1000.0);
            }
            t.bytes += len;
            t.pixels += area;
        }
    }
    if let Some((at, (thread, process))) = began {
        let wall = at.elapsed().as_secs_f32();
        let (thread_now, process_now) = cpu_now();
        t.fps = frames as f32 / wall.max(1e-6);
        t.thread_cores = (thread_now - thread).as_secs_f32() / wall.max(1e-6);
        t.process_cores = (process_now - process).as_secs_f32() / wall.max(1e-6);
    }
    for v in [
        &mut t.read,
        &mut t.grab,
        &mut t.upload,
        &mut t.encode,
        &mut t.changed,
    ] {
        v.sort_by(f32::total_cmp);
    }
    Ok(t)
}

/// This build and system, in a line, for a report someone pastes.
fn system_line() -> String {
    let os = {
        #[cfg(target_os = "linux")]
        {
            let name = fs::read_to_string("/etc/os-release")
                .ok()
                .and_then(|t| {
                    t.lines()
                        .find_map(|l| l.strip_prefix("PRETTY_NAME="))
                        .map(|v| v.trim_matches('"').to_owned())
                })
                .unwrap_or_else(|| "Linux".to_owned());
            let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
            format!("{name}, kernel {}", kernel.trim())
        }
        #[cfg(windows)]
        {
            crate::encode::d3d::windows_version()
        }
        #[cfg(target_os = "macos")]
        {
            "macOS".to_owned()
        }
    };
    format!(
        "pace-host {} on {os}, {}",
        pace_update::version_line(),
        std::env::consts::ARCH
    )
}

pub(super) fn bench(screen: &Screen, args: BenchArgs) -> anyhow::Result<()> {
    use crate::{
        encode::{self, EncoderConfig, Kind, select},
        platform::{Capture, ScreenCapture},
    };
    use pace_protocol::control::{Codec, choose_formats};

    #[cfg(target_os = "linux")]
    let paced = args.console.is_some();
    #[cfg(not(target_os = "linux"))]
    let paced = false;
    #[cfg(target_os = "linux")]
    let mut capture = match args.console {
        Some((size, fourcc, fps)) => Capture::new(crate::linux::Capture::Console(Box::new(
            crate::system::console::ConsoleCapture::test(size, fourcc, fps)?,
        ))),
        None => Capture::for_screen(screen)?,
    };
    #[cfg(not(target_os = "linux"))]
    let mut capture = Capture::for_screen(screen)?;
    // The primary monitor, which a session shows first.
    let primary = capture
        .monitors()
        .fallback()
        .map(|m| crate::platform::Shown::Monitor(m.id.clone()));
    if let Some(primary) = primary
        && capture.show(&primary)?
    {
        capture.resize()?;
    }
    if let Some(limit) = args.fit {
        let before = (capture.width(), capture.height());
        let scaled = capture.fit_within(limit)?;
        // A capture that scales on the CPU (every monitor as one
        // picture) takes the new size at its next resize.
        if capture.resized() {
            capture.resize()?;
        }
        if !scaled && (capture.width(), capture.height()) == before {
            println!("this capture doesn't scale; the encoder scales it");
        }
    }
    // A capture that does not scale is scaled by the encoder, as in a
    // session.
    let captured = (capture.width(), capture.height());
    let (width, height) = args.fit.map_or(captured, |limit| {
        crate::platform::fit_within(captured, limit)
    });
    let size = if (width, height) == captured {
        format!("{width}x{height}")
    } else {
        format!("{}x{} scaled to {width}x{height}", captured.0, captured.1)
    };
    let config = |format| EncoderConfig {
        width,
        height,
        fps: 60,
        bitrate_kbps: args.bitrate_kbps,
        format,
        preset: args.preset,
        source: ((width, height) != captured).then_some(captured),
        h264_baseline: false,
    };
    // As a session would choose for a viewer that decodes everything.
    let all = [Codec::Av1, Codec::Hevc, Codec::H264];
    let wanted = |encodable: &[encode::Format]| {
        choose_formats(
            &all,
            &all,
            encodable,
            args.codec.only(),
            args.chroma == ChromaChoice::Yuv444,
        )
    };
    let link = capture.link();
    let line = |name: &str, v: &[f32]| {
        println!(
            "{name:<22} mean {:5.2}  p50 {:5.2}  p99 {:5.2}  max {:5.2} ms",
            v.iter().sum::<f32>() / v.len().max(1) as f32,
            percentile(v, 0.5),
            percentile(v, 0.99),
            v.last().copied().unwrap_or(0.0)
        );
    };
    let screen_pixels = captured.0 as u64 * captured.1 as u64;

    // One encoder, in detail.
    if let Some(choice) = args.choice {
        let Some(&format) = wanted(&encode::formats(choice, &link, args.codec)).first() else {
            // It makes nothing that was asked for. Asked for H.264, each
            // of its candidates says why.
            let whys: Vec<String> = encode::candidates(choice, &link)
                .iter()
                .filter_map(|pick| {
                    select::open_one(pick, config(encode::H264_420), &link, select::Mode::Afresh)
                        .err()
                        .map(|e| format!("{}: {e:#}", pick.name()))
                })
                .collect();
            anyhow::bail!(
                "that encoder doesn't make that codec here{}{}",
                if whys.is_empty() { "" } else { ": " },
                whys.join("; ")
            );
        };
        let opened = encode::open(choice, config(format), &link, select::Mode::Afresh)
            .map_err(|(e, _)| e)?;
        if opened.report.attempts.len() > 1 {
            println!("{}", opened.report.line());
        }
        let mut encoder = opened.encoder;
        capture.set_direct(encoder.direct())?;
        let source = match capture.pinnable_memory() {
            _ if encoder.direct() => "kept on the GPU",
            // SAFETY: `encoder` is dropped before `capture` below.
            Some((addr, len)) if args.pin => match unsafe { encoder.pin_source(addr, len) } {
                Some(true) => "page-locked",
                Some(false) => "pageable",
                None => "system memory",
            },
            Some(_) => "pageable",
            None => "system memory",
        };
        let (name, upload_stage) = (encoder.describe(), encoder.upload_stage());
        let mut t = time_encoder(
            &mut capture,
            &mut encoder,
            args.frames,
            args.full,
            args.wait,
            paced,
        )?;
        drop(encoder);
        let frames = args.frames.max(1);
        println!(
            "{size}, {}, {name}, {format}, {} frames, {} bytes a frame, {:.1}% of the screen grabbed per frame, source {source}",
            capture.describe(),
            args.frames,
            t.bytes / frames as usize,
            t.pixels as f64 * 100.0 / (screen_pixels * frames as u64) as f64,
        );
        if !t.read.is_empty() {
            line("screen read", &t.read);
        }
        line("screen grab", &t.grab);
        line(upload_stage, &t.upload);
        line("encode", &t.encode);
        if paced {
            println!(
                "{:.1} frames a second; the capture and encode thread used {:.1}% of a core, \
                 the whole process {:.1}% (the stand-in screen's painting included)",
                t.fps,
                t.thread_cores * 100.0,
                t.process_cores * 100.0
            );
        }
        if !t.changed.is_empty() && t.changed.len() < t.encode.len() {
            line("encode, changed frames", &std::mem::take(&mut t.changed));
        }
        return Ok(());
    }

    // Every encoder this computer has, one after another: a report to
    // paste. Each line names the encoder, the GPU and its driver, so
    // whoever reads it knows what ran.
    println!("{}", system_line());
    println!(
        "Screen: {size}, {}{}",
        capture.describe(),
        if args.full {
            ", the whole screen grabbed every frame"
        } else {
            ", only what changed grabbed"
        }
    );
    println!(
        "{} frames with each encoder at {} kb/s. Times are milliseconds a frame, median and \
             99th percentile.",
        args.frames, args.bitrate_kbps
    );
    let picks = encode::candidates(EncoderChoice::Auto, &link);
    let mut in_use: Option<String> = None;
    let mut timed = 0;
    // Whether every run saw less than a hundredth of the screen change.
    let mut still = true;
    for pick in &picks {
        // Each format this encoder may make of what was asked for:
        // HEVC and H.264, for a GPU's.
        let makes: Vec<encode::Format> = wanted(
            &[Codec::Av1, Codec::Hevc, Codec::H264]
                .into_iter()
                .flat_map(|codec| {
                    [encode::Chroma::Yuv444, encode::Chroma::Yuv420]
                        .map(|chroma| encode::Format::new(codec, chroma))
                })
                .filter(|&format| encode::makes(pick, format))
                .collect::<Vec<_>>(),
        );
        if makes.is_empty() {
            // It makes nothing here; asked for H.264, it says why.
            match select::open_one(pick, config(encode::H264_420), &link, select::Mode::Afresh) {
                Ok(_) => {}
                Err(e) => println!("{}\n    passed over: {e:#}", pick.name()),
            }
            continue;
        }
        for format in makes {
            // `set_direct(false)` below drops the capture's shared GPU
            // texture, so each encoder asks for a fresh link before opening.
            let link = capture.link();
            let opened = select::open_one(pick, config(format), &link, select::Mode::Afresh);
            let (mut encoder, trial) = match opened {
                Ok(opened) => opened,
                Err(e) => {
                    println!("{}, {format}\n    passed over: {e:#}", pick.name());
                    continue;
                }
            };
            capture.set_direct(encoder.direct())?;
            let path = if pick.kind == Kind::Software {
                "on the CPU"
            } else if encoder.direct() {
                "picture stays on the GPU"
            } else {
                "picture uploaded from system memory"
            };
            let timings = time_encoder(
                &mut capture,
                &mut encoder,
                args.frames,
                args.full,
                args.wait,
                paced,
            );
            drop(encoder);
            capture.set_direct(false)?;
            match timings {
                Ok(t) => {
                    timed += 1;
                    let frames = args.frames.max(1);
                    still &= t.pixels < screen_pixels * frames as u64 / 100;
                    println!(
                        "{}, {format}, {path}\n    open and first frames {:.0} ms; grab \
                             {:.2} / {:.2}; upload {:.2} / {:.2}; encode {:.2} / {:.2}; {} bytes \
                             a frame; {:.0}% of the screen changed a frame",
                        pick.name(),
                        trial.open_ms + trial.first_frame_ms + trial.frame_ms,
                        percentile(&t.grab, 0.5),
                        percentile(&t.grab, 0.99),
                        percentile(&t.upload, 0.5),
                        percentile(&t.upload, 0.99),
                        percentile(&t.encode, 0.5),
                        percentile(&t.encode, 0.99),
                        t.bytes / frames as usize,
                        t.pixels as f64 * 100.0 / (screen_pixels * frames as u64) as f64,
                    );
                    in_use.get_or_insert_with(|| format!("{} ({format})", pick.name()));
                }
                Err(e) => println!(
                    "{}, {format}, {path}\n    FAILED while encoding: {e:#}",
                    pick.name()
                ),
            }
        }
    }
    if !picks.iter().any(|p| p.kind.tried()) {
        println!("GPU encoders: {}", encode::none_found());
    }
    if !args.full && still {
        println!(
            "Little moved on the screen during this run, so these are the times of an idle \
                 screen. For what a game costs, run it again with one (or a video) playing, or \
                 with --full."
        );
    }
    match in_use {
        Some(name) => println!("A session started now would encode with {name}."),
        None => println!("No encoder here would start: `pace doctor` says what to do."),
    }
    anyhow::ensure!(timed > 0, "no encoder could be timed");
    Ok(())
}
