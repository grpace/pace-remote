//! The desktop viewer: one computer's screen in a native window of its
//! own, with mouse and keyboard sent back. The app's Pop Out, and what
//! `pace open` starts. The session is `pace_client`'s, as every
//! client's is; decoding, sound and controllers are this crate's library,
//! shared with the app, and the window here draws decoded pictures
//! straight from the GPU where it can.

// A lock is taken as a panic left it (`pace_network::lock`), so one bug
// on a thread does not panic every thread after it; what may fail says so.
#![cfg_attr(not(test), deny(clippy::unwrap_used))]

mod agent;
mod clipboard;
#[cfg(target_os = "linux")]
mod display_lost;
mod focus;
mod full_screen;
mod glass;
mod kit;
mod overlay;
mod present;
mod report;
mod session_bar;
mod share;
mod stats;
mod text;
mod touchscreen;
mod wake;
mod window;
#[cfg(target_os = "linux")]
mod x11_clip;

use anyhow::Context;
use clap::{Parser, Subcommand};
use pace_client::{ConnectOptions, EndKind, Native, SessionState};
use pace_network::lock::Locked;
use pace_network::{Identity, fleet::FleetDir};
use pace_protocol::{now_micros, video::FrameMeta};
use pace_viewer::{
    audio::Audio,
    convert, decode,
    events::{Bridge, Event},
    metered,
    pipeline::{self, Control, Decoding, Fresh, Swap, copy_plane},
};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, atomic::Ordering},
    time::Duration,
};

#[derive(Parser)]
#[command(version = pace_update::version_line(), about = "View and control one of your computers")]
struct Cli {
    /// Where the viewer keeps its key and what it remembers of hosts.
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Where this machine's fleet (root key, roster) is kept, shared with
    /// its host and the `pace` command. By default the local data
    /// directory's `pace-remote/fleet`.
    #[arg(long, global = true)]
    fleet_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Open a computer's screen.
    Connect(ConnectArgs),
    #[command(flatten)]
    Agent(agent::Word),
    /// Serve computer use to an AI agent over MCP, on standard input and
    /// output: the fleet's computers, screenshots, clicks, typing and keys.
    Mcp(agent::mcp::McpArgs),
}

/// How decoded pictures reach the screen (`--present`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Present {
    Auto,
    Copy,
}

#[derive(clap::Args, Clone)]
pub struct ConnectArgs {
    /// The computer: its name in your fleet, or its tailnet name or
    /// address, with an optional `:port`.
    #[arg(value_name = "NAME")]
    pub host: String,
    /// What to call the computer in this viewer's windows and titles: its
    /// name in your fleet, which the app passes. By default the fleet's
    /// name for it once connected, and before that what was typed.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,
    /// Disconnect Others: end every other device's session on the host
    /// as this one joins. Only when you mean to: each is told which
    /// device disconnected it. Without it, a computer other devices have
    /// open is joined, and they stay.
    #[arg(long)]
    pub disconnect_others: bool,
    /// Open the computer as its guest, with this invite link: the
    /// computer is then not one of your fleet's, NAME is only what to
    /// call it, and its owner decides what this device may do there.
    /// `pace open --guest LINK` asks to be let in first.
    #[arg(long, value_name = "LINK", requires = "guest_name")]
    pub guest: Option<String>,
    /// The name this device gives itself as a guest.
    #[arg(long, value_name = "NAME", requires = "guest")]
    pub guest_name: Option<String>,
    /// Highest frame rate to ask for.
    #[arg(long, default_value_t = 60)]
    pub fps: u32,
    /// Video bitrate to ask for, in kilobits per second. 0 lets the host choose.
    #[arg(long, default_value_t = 0)]
    pub bitrate: u32,
    /// Wait for the display's refresh before showing a frame. Off by
    /// default: lowest latency, possible tearing.
    #[arg(long)]
    pub vsync: bool,
    /// Where to decode video.
    #[arg(long, value_enum, default_value = "auto")]
    pub decoder: decode::Backend,
    /// The video codec to ask for: auto takes the best for this computer
    /// and the network; any other is asked for, and a host that cannot
    /// send it (it does not make it, or another device viewing does not
    /// decode it) sends another and says why.
    #[arg(long, value_enum, default_value = "auto")]
    pub codec: decode::CodecWanted,
    /// How decoded pictures reach the screen. `auto`: straight from the GPU
    /// that decoded them, where that works (Vulkan Video with a Vulkan
    /// renderer on Linux, D3D11VA with Direct3D 11 on Windows,
    /// VideoToolbox with Metal on a Mac), else through system memory.
    /// `copy`: always through system memory.
    #[arg(long, value_enum, default_value = "auto")]
    pub present: Present,
    /// How the picture is resampled when shown at another size than the
    /// stream's (a resized window, a reduced stream): `sharp`, the
    /// viewer's own filter, which keeps text crisp, or `linear`, the
    /// GPU's bilinear. One stream pixel on one screen pixel is never
    /// resampled. By default `PACE_SCALER`, else `sharp`.
    #[arg(long, value_enum)]
    pub scaler: Option<pace_viewer::scale::Scaler>,
    /// Threads for software decoding.
    #[arg(long, default_value_t = 4)]
    pub decode_threads: usize,
    /// Window size as WIDTHxHEIGHT. By default the stream's own size, or
    /// smaller when that would not fit the screen.
    #[arg(long, value_parser = parse_size)]
    pub window: Option<(u32, u32)>,
    /// Ask for the host's full resolution even when it is larger than
    /// this screen, to zoom into a large display. By default a host that
    /// can scale cheaply sends no more pixels than this screen shows.
    #[arg(long)]
    pub full_resolution: bool,
    /// Ask the computer for a screen of this one's size, made for the
    /// session, instead of one of its own monitors: a computer with no
    /// monitor then has a screen to show, and a larger or smaller one
    /// fits this display. The Session Bar's Monitors menu has the same
    /// choice, and remembers it for the computer.
    #[arg(long)]
    pub my_size: bool,
    /// Blank the computer's own monitors while the session lasts, so
    /// nobody in the room reads along. Also in the Monitors menu.
    #[arg(long)]
    pub privacy: bool,
    /// Use this device as a second screen of the computer, for someone
    /// sitting at it: a screen this size added beside its monitors, with
    /// nothing blanked and nothing remembered.
    #[arg(long, conflicts_with_all = ["my_size", "privacy"])]
    pub second_screen: bool,
    /// Connect even if the address is neither on a tailnet nor this
    /// machine. Off by default: sessions are meant to stay inside your
    /// tailnet.
    #[arg(long)]
    pub allow_any_address: bool,
    /// Open in full screen, with every key going to the computer.
    #[arg(long)]
    pub fullscreen: bool,
    /// Open on the display at this point of the desktop, as X,Y in the
    /// window system's coordinates: the app passes its own window's
    /// middle. By default the display under the pointer.
    #[arg(long, value_parser = parse_point, allow_hyphen_values = true, hide = true)]
    pub at: Option<(i32, i32)>,
    /// Start with the sound muted, as the app's tab had it (Pop Out).
    #[arg(long, hide = true)]
    pub muted: bool,
    /// Start with every key going to the computer, Capture Keys on, as
    /// the app's tab had it (Pop Out).
    #[arg(long, hide = true)]
    pub capture_keys: bool,
    /// The viewer's data directory, for what its window remembers on this
    /// device (that the full screen hint was said). Set before connecting.
    #[arg(skip)]
    pub data_dir: Option<PathBuf>,
    /// Close after this many seconds (for measurements).
    #[arg(long)]
    pub duration: Option<f32>,
    /// Write a latency report to this file on exit.
    #[arg(long)]
    pub stats_json: Option<PathBuf>,
    /// Read the pace-beacon timecode from the video to measure latency
    /// from the host's screen to this one.
    #[arg(long)]
    pub beacon: bool,
    /// With --beacon: click the beacon this often, in milliseconds, to
    /// measure the time from a click to the frame that shows its effect.
    #[arg(long)]
    pub click_every_ms: Option<u64>,
    /// Play no sound, and ask the host for none. Also turned on by a
    /// non-empty $PACE_NO_AUDIO.
    #[arg(long)]
    pub no_audio: bool,
    /// Keep this computer's game controllers to itself: send none to the
    /// host.
    #[arg(long)]
    pub no_gamepads: bool,
    /// Keep this computer's clipboard to itself: send none of it to the
    /// host and take none of the host's. The Session Bar's More menu
    /// turns it on for the session.
    #[arg(long)]
    pub no_clipboard: bool,
    /// This computer's connection costs money by the byte (a phone's
    /// hotspot, a metered plan): the host then sends nothing extra to
    /// learn the network while the screen is idle, and starts lower.
    /// Without this, the system's own word decides, at connect and when
    /// it changes: NetworkManager's on Linux, the connection's cost on
    /// Windows, the network path's on a Mac.
    #[arg(long)]
    pub metered: bool,
    /// Testing only: throw away this percentage of video and audio packets
    /// as they arrive, to exercise recovery from loss.
    #[arg(long, default_value_t = 0.0, hide = true)]
    pub simulate_loss: f32,
    /// Testing only, with --simulate-loss: lose packets in runs of this
    /// average length instead of one at a time.
    #[arg(long, default_value_t = 1.0, hide = true)]
    pub simulate_burst: f32,
    /// Testing only: scramble every frame before decoding it, to show what
    /// the viewer says of a stream it cannot decode.
    #[arg(long, hide = true)]
    pub simulate_garbled: bool,
    /// Testing only: hold the decoder this many milliseconds every three
    /// seconds, as one that opens or catches up does, to show the stream
    /// going on meanwhile.
    #[arg(long, default_value_t = 0, hide = true)]
    pub simulate_stall: u32,
    /// Testing only: refuse pictures with a side longer than this, to show
    /// what the viewer says of a stream past its limit.
    #[arg(long, hide = true)]
    pub simulate_max_side: Option<u32>,
    /// Testing only: treat FFmpeg's H.264 decoder as OpenH264's, so the
    /// rule for which library may be used applies to it.
    #[arg(long, hide = true)]
    pub simulate_openh264: bool,
    /// Testing only: once connected, send these files to the host as if
    /// they had been dropped on the window.
    #[arg(long, hide = true, num_args = 1..)]
    pub send_files: Vec<PathBuf>,
    /// Testing only: connect again at each of these times, in seconds from
    /// the start, as a change of picture preset does (the connection
    /// closed and a new one opened at once), to measure a reconnect.
    #[arg(long, hide = true, value_delimiter = ',')]
    pub simulate_redial_at: Vec<f32>,
    /// Testing only: open with this picture preset, as if it had been
    /// chosen in the Session Bar (balanced, work, games,
    /// save-data), to measure what each asks.
    #[arg(long, hide = true, value_parser = picture_preset)]
    pub picture: Option<pace_client::PicturePreset>,
}

/// A picture preset by its name in a menu, lower case with dashes.
fn picture_preset(name: &str) -> Result<pace_client::PicturePreset, String> {
    let named = |p: &pace_client::PicturePreset| p.name().to_lowercase().replace(' ', "-");
    pace_client::PicturePreset::ALL
        .into_iter()
        .find(|p| named(p) == name)
        .ok_or_else(|| {
            let all: Vec<_> = pace_client::PicturePreset::ALL.iter().map(named).collect();
            format!("not a picture preset (one of {})", all.join(", "))
        })
}

impl ConnectArgs {
    /// The filter for a picture at another size: `--scaler`, else
    /// `PACE_SCALER`, else sharp.
    pub fn scaler(&self) -> pace_viewer::scale::Scaler {
        self.scaler
            .unwrap_or_else(pace_viewer::scale::Scaler::from_env)
    }

    /// Whether the sharp scaler was asked for by name (`--scaler sharp`,
    /// else `PACE_SCALER=sharp`): then a window drawn in software uses it
    /// too.
    pub fn sharp_forced(&self) -> bool {
        match self.scaler {
            Some(choice) => choice == pace_viewer::scale::Scaler::Sharp,
            None => pace_viewer::scale::forced(),
        }
    }
}

fn parse_size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text
        .split_once(['x', 'X'])
        .ok_or("expected WIDTHxHEIGHT, such as 1280x720")?;
    match (w.parse::<u32>(), h.parse::<u32>()) {
        (Ok(w), Ok(h)) if w >= 64 && h >= 64 => Ok((w, h)),
        _ => Err("expected WIDTHxHEIGHT of at least 64x64, such as 1280x720".to_owned()),
    }
}

fn parse_point(text: &str) -> Result<(i32, i32), String> {
    let (x, y) = text
        .split_once(',')
        .ok_or("expected X,Y, such as 1920,540")?;
    match (x.trim().parse::<i32>(), y.trim().parse::<i32>()) {
        (Ok(x), Ok(y)) => Ok((x, y)),
        _ => Err("expected X,Y in whole pixels, such as 1920,540".to_owned()),
    }
}

/// How a picture ready to upload is stored, and so which texture takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TextureLayout {
    /// 4:2:0 in three planes.
    #[default]
    I420,
    /// 4:2:0 in two planes, U and V interleaved.
    Nv12,
    /// Packed BGRX, 4 bytes a pixel: 4:4:4 pictures, converted on the CPU
    /// because the renderer has no 4:4:4 texture.
    Bgrx,
}

/// A decoded picture in buffers the viewer owns, ready to upload.
#[derive(Default)]
pub struct Decoded {
    pub width: usize,
    pub height: usize,
    pub layout: TextureLayout,
    /// The luma plane; for `Bgrx`, the packed pixels.
    pub y: Vec<u8>,
    /// U for `I420`; interleaved U and V for `Nv12`; unused for `Bgrx`.
    pub u: Vec<u8>,
    /// V for `I420`; unused otherwise.
    pub v: Vec<u8>,
    /// The picture itself, still on the GPU that decoded it: then the
    /// planes above are stale and `layout` says nothing, and only the
    /// window's presenter for that GPU can show it.
    pub gpu: Option<decode::GpuFrame>,
    pub color: decode::ColorInfo,
    pub meta: Option<FrameMeta>,
    pub bytes: usize,
    pub received_us: u64,
    pub decoded_us: u64,
    /// When to show it (`pace_client::Pacer`), in nanoseconds of
    /// [`pacing_ns`]: when it was decoded, unless pictures are paced to
    /// the display's refresh.
    pub due_ns: i64,
}

pub use pace_client::pacing_clock_ns as pacing_ns;

/// The most decoded pictures waiting for their refresh: one showing soon,
/// one behind it, and the newest. Past that the oldest is dropped.
const MOST_WAITING: usize = 3;

/// Hand-off from the decode thread to the UI thread. Only the newest
/// picture is kept, unless pictures are paced to the display's refresh
/// (`--vsync` with a preset that favors motion): then those not yet due
/// wait their turn, a frame or two at most (`pace_client::Pacer`).
#[derive(Default)]
pub struct Handoff {
    pub latest: Mutex<std::collections::VecDeque<Decoded>>,
    /// When each picture is due.
    pub pacer: Mutex<pace_client::Pacer>,
    pub ready: Condvar,
    /// Buffers to reuse, so steady state allocates nothing per frame.
    pub spare: Mutex<Vec<Decoded>>,
    pub superseded: std::sync::atomic::AtomicU64,
    /// What the window and the decode thread share about the decoder.
    pub control: Arc<Control>,
}

impl Handoff {
    /// The newest picture due by `by_ns`, if one came: older ones due too
    /// are never shown, and go back.
    pub fn take_due(&self, by_ns: i64) -> Option<Decoded> {
        let mut waiting = self.latest.locked();
        let due = waiting.iter().take_while(|d| d.due_ns <= by_ns).count();
        let mut taken: Vec<Decoded> = waiting.drain(..due).collect();
        drop(waiting);
        let newest = taken.pop();
        self.recycle(taken);
        newest
    }

    /// When the next picture waiting is due, if one waits.
    pub fn next_due_ns(&self) -> Option<i64> {
        self.latest.locked().front().map(|d| d.due_ns)
    }

    /// Pictures never shown, replaced by newer ones: they go back to their
    /// decoder now, not when their buffers are next used.
    fn recycle(&self, pictures: Vec<Decoded>) {
        if pictures.is_empty() {
            return;
        }
        self.superseded
            .fetch_add(pictures.len() as u64, Ordering::Relaxed);
        let mut spare = self.spare.locked();
        for mut picture in pictures {
            picture.gpu = None;
            spare.push(picture);
        }
    }

    /// Leaves `swap` for the decode thread, and asks the host for the
    /// keyframe it waits for.
    pub fn ask(&self, swap: Swap) {
        self.control.ask(swap);
    }

    /// Asks the host for a keyframe, so a fresh picture comes at once.
    /// The window does when a picture it held on the GPU is lost: on a
    /// still screen the next would otherwise be a long time coming.
    pub fn want_keyframe(&self) {
        self.control.want_keyframe();
    }

    /// Takes a decoded picture, on the decode thread: left on the GPU, or
    /// copied out of the decoder's buffers into ones the viewer owns.
    fn take(&self, fresh: Fresh<'_, '_>) {
        let picture = fresh.picture;
        let mut out = self.spare.locked().pop().unwrap_or_default();
        let (w, h) = (picture.width, picture.height);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        out.gpu = picture.gpu.take();
        out.layout = match picture.layout {
            // Nothing to copy: the picture is where it will be drawn from,
            // and its presenter knows its layout.
            _ if out.gpu.is_some() => TextureLayout::Nv12,
            decode::Layout::I420 => {
                copy_plane(&mut out.y, picture.planes[0], picture.strides[0], w, h);
                copy_plane(&mut out.u, picture.planes[1], picture.strides[1], cw, ch);
                copy_plane(&mut out.v, picture.planes[2], picture.strides[2], cw, ch);
                TextureLayout::I420
            }
            decode::Layout::Nv12 => {
                copy_plane(&mut out.y, picture.planes[0], picture.strides[0], w, h);
                copy_plane(
                    &mut out.u,
                    picture.planes[1],
                    picture.strides[1],
                    cw * 2,
                    ch,
                );
                TextureLayout::Nv12
            }
            decode::Layout::Yuv444 | decode::Layout::Nv24 | decode::Layout::Vuyx => {
                // Converted here instead of copied: about the same work, and
                // the renderer has no 4:4:4 texture to copy into.
                convert::yuv444_to_bgrx(picture, &mut out.y);
                TextureLayout::Bgrx
            }
        };
        out.width = w;
        out.height = h;
        out.color = picture.color;
        out.meta = Some(fresh.meta);
        out.bytes = fresh.bytes;
        out.received_us = fresh.received_us;
        out.decoded_us = now_micros();
        out.due_ns = self
            .pacer
            .locked()
            .arrived(pacing_ns(), fresh.meta.capture_us);

        let mut waiting = self.latest.locked();
        waiting.push_back(out);
        let over = waiting.len().saturating_sub(MOST_WAITING);
        let dropped: Vec<Decoded> = waiting.drain(..over).collect();
        drop(waiting);
        self.recycle(dropped);
        self.ready.notify_one();
        wake::wake();
    }
}

fn main() {
    if let Err(e) = run() {
        let called = std::env::var("PACE_CALLED_AS").ok();
        eprintln!(
            "{}",
            pace_protocol::text::error_line("pace-viewer", called.as_deref(), &format!("{e:#}"))
        );
        pace_viewer::end(1);
    }
    pace_viewer::end(0);
}

fn run() -> anyhow::Result<()> {
    let _timer = pace_network::high_res_timer();
    #[cfg(target_os = "macos")]
    pace_clipboard::mac::keeper_if_asked();
    let cli = Cli::parse();
    // A session's thread never waits for the terminal (`pace_network::log`).
    // An agent's words say only what they did, and the MCP server what it
    // opened and closed.
    let (lines, _log) = pace_network::log::to_stderr();
    let quiet = match cli.command {
        Command::Connect(_) => "info",
        Command::Agent(_) => "warn",
        Command::Mcp(_) => "warn,pace_viewer::agent=info",
    };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| quiet.into()),
        )
        .with_writer(move || lines.clone())
        .init();
    // A bug on any thread is in the log the app names when the window
    // stops (its decoder's or its sound's would leave the window up).
    pace_network::log::tell_panics(|line| tracing::error!("{line}"));

    match cli.command {
        Command::Agent(word) => return agent::run(word, cli.data_dir),
        Command::Mcp(args) => return agent::mcp::serve(cli.data_dir, args),
        Command::Connect(_) => {}
    }
    let data_dir = match cli.data_dir {
        Some(dir) => dir,
        None => pace_network::standin::data_root()?.join("viewer"),
    };
    let fleet = FleetDir::new(match cli.fleet_dir {
        Some(dir) => dir,
        None => FleetDir::default_path()?,
    });

    match cli.command {
        Command::Agent(_) | Command::Mcp(_) => {}
        Command::Connect(mut args) => {
            let unattended = args.duration.is_some();
            let result = loop {
                // A second try (Open Again, Disconnect Others) reads the same
                // key again.
                let identity = match Identity::load_or_create(&data_dir.join("device-key.pem")) {
                    Ok(identity) => identity,
                    Err(e) => break Err(e.into()),
                };
                match connect(args.clone(), identity, &data_dir, fleet.clone()) {
                    Err(e) if e.downcast_ref::<Full>().is_some() => {
                        let Full(on, member) = e.downcast::<Full>().expect("checked");
                        let who = if on.is_empty() {
                            "other devices".to_owned()
                        } else {
                            on
                        };
                        // The fleet's name for it, never its address when
                        // that is known.
                        let host = args
                            .name
                            .clone()
                            .or(member)
                            .unwrap_or_else(|| Target::parse(&args.host).short());
                        eprintln!(
                            "{host} is open on {who}, the most it can have open at once. \
                             --disconnect-others disconnects them"
                        );
                        if report::watched() {
                            // The app says who has it and offers Disconnect
                            // Others.
                            report::last("full", &who);
                            pace_viewer::end(1);
                        }
                        if unattended
                            || !window::show_offer(
                                &format!("{host} is open on {who}"),
                                "That's the most devices it can have open at once. Disconnect \
                                 Others ends their sessions, and each is told this device did it.",
                                "Press Enter to disconnect the others, or any other key to close.",
                            )
                        {
                            pace_viewer::end(1);
                        }
                        args.disconnect_others = true;
                    }
                    // Chosen in the window of a session that ended: open
                    // the computer again, joining whoever is there or, by
                    // the person's choice, disconnecting them.
                    Err(e) if e.is::<Again>() => {
                        let Again { disconnect_others } = e.downcast::<Again>().expect("checked");
                        args.disconnect_others = disconnect_others;
                    }
                    other => break other,
                }
            };
            match result {
                Ok(None) => {}
                // Already shown in the session's window.
                Ok(Some(reason)) => {
                    // The host chose the words of its own reasons.
                    eprintln!("Session ended: {}", pace_protocol::text::shown(&reason));
                    pace_viewer::end(1);
                }
                Err(e) => {
                    let message = pace_protocol::text::shown(&format!("{e:#}")).into_owned();
                    eprintln!("{message}");
                    if report::watched() {
                        // The app that started it says so, with Open
                        // Again: no window waits here for a key.
                        report::last("failed", &message);
                    } else if !unattended {
                        // Someone who started the viewer from a menu or a
                        // shortcut has no terminal to read this in: the
                        // session's own panel, as a dialog.
                        match e.downcast_ref::<Couldnt>() {
                            Some(Couldnt(panel, _)) => window::show_error(
                                &panel.title,
                                &panel.body,
                                panel.for_ai.as_deref(),
                            ),
                            None => window::show_error("Couldn't Connect", &message, None),
                        }
                    }
                    pace_viewer::end(1);
                }
            }
        }
    }
    Ok(())
}

/// Ends a session and waits, a moment at most, until its decoder has
/// closed, when dropped: on every way out of [`connect`], a failed connect
/// included. A program that exits while a GPU decoder still closes on the
/// session's thread crashes in the driver (NVIDIA's EGL and Vulkan, seen
/// after "Couldn't connect").
struct LetGo(Arc<pace_client::Session>, Arc<pipeline::Control>);

impl Drop for LetGo {
    fn drop(&mut self) {
        self.0.close();
        self.1.wait_ended(Duration::from_secs(4));
    }
}

/// The session couldn't start: its panel, said on one line as the `pace`
/// command says it, and the name it calls the computer.
#[derive(Debug)]
struct Couldnt(pace_client::EndedPanel, String);

impl std::fmt::Display for Couldnt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&pace_client::command_line(&self.0, &self.1))
    }
}

impl std::error::Error for Couldnt {}

/// As many devices have the host's screen open as can at once: who, as
/// the host said it, and the fleet's name for the host when the exchange
/// said it.
#[derive(Debug)]
struct Full(String, Option<String>);

/// The session ended and the person chose, in its window, to open the
/// computer again: joining whoever is there, or disconnecting them.
#[derive(Debug)]
struct Again {
    disconnect_others: bool,
}

impl std::fmt::Display for Again {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("opening the computer again")
    }
}

impl std::error::Error for Again {}

impl std::fmt::Display for Full {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the computer's screen is open on {}", self.0)
    }
}

impl std::error::Error for Full {}

/// A host as the user named it. The name, not the address it resolves to,
/// is what a saved key belongs to: tailnet addresses can change.
struct Target {
    /// `host:port`, lowercased.
    name: String,
}

impl Target {
    /// The host's name without its port, for a sentence.
    fn short(&self) -> String {
        self.name
            .rsplit_once(':')
            .map_or(self.name.as_str(), |(h, _)| h)
            .trim_matches(['[', ']'])
            .to_owned()
    }

    fn parse(input: &str) -> Self {
        let input = input.trim().to_ascii_lowercase();
        let has_port = input.parse::<SocketAddr>().is_ok()
            || (input.parse::<std::net::IpAddr>().is_err()
                && input
                    .rsplit_once(':')
                    .is_some_and(|(_, p)| p.parse::<u16>().is_ok()));
        let name = if has_port {
            input
        } else if input.contains(':') {
            // A bare IPv6 address needs brackets before a port.
            format!("[{input}]:{}", pace_protocol::DEFAULT_PORT)
        } else {
            format!("{input}:{}", pace_protocol::DEFAULT_PORT)
        };
        Self { name }
    }
}

/// Runs a session. `Ok(Some(reason))` when the host or the link ended it
/// for a reason the user has been shown and should know.
fn connect(
    args: ConnectArgs,
    identity: Identity,
    data_dir: &Path,
    fleet: FleetDir,
) -> anyhow::Result<Option<String>> {
    let target = Target::parse(&args.host);
    // The local network is looked at from the start, beside SDL and the
    // decoder: a computer there has answered by the time the session
    // looks for it (`pace_client`'s `ways`), instead of being waited for.
    pace_network::lan::look();
    let handoff = Arc::new(Handoff::default());
    if let Some(side) = args.simulate_max_side {
        decode::simulate_max_side(side);
    }
    if args.simulate_openh264 {
        pace_viewer::openh264::simulate();
    }
    handoff
        .control
        .garble
        .store(args.simulate_garbled, Ordering::Relaxed);
    handoff
        .control
        .stall_ms
        .store(args.simulate_stall, Ordering::Relaxed);

    // SDL, started once: what the host is told of this display, and the
    // window, both come from it.
    let opening = window::Opening::new(args.at)?;
    let facts = opening.facts();
    // Open the decoder before connecting. Opening a GPU decoder can take a
    // few hundred milliseconds, and the host starts sending the moment it
    // has said hello: with the decoder not yet running, those first frames
    // queued up and were then shown late, all at once. It also means a
    // decoder that cannot start is an error before anything else happens.
    // The same goes for finding out what this machine decodes: each codec
    // is tried on the device, and only what works is offered to the host.
    // On Windows the window comes first, so they are tried on its own
    // device; elsewhere it is made while the host answers. Where the last
    // run already found what decodes here, the host is offered that at
    // once, and the device opens while it answers too.
    #[cfg(windows)]
    let (decoders, opened) = {
        let (decoders, opened) = window_then_decoders(&args, opening)?;
        decoders.decodes_asked(args.codec)?;
        (pipeline::Ahead::of(decoders).asking(args.codec), opened)
    };
    #[cfg(not(windows))]
    let (decoders, opened) = (
        pipeline::probe_ahead(
            args.decoder,
            args.decode_threads,
            args.codec,
            Some(data_dir.join("decoders.json")),
        )
        .context("Couldn't start the video decoder")?,
        opening,
    );
    let pipeline::Ahead {
        offer:
            pipeline::Offer {
                codecs,
                codecs_444,
                codecs_hw,
                codec_asked,
                scaled_hevc,
                h264_recovery,
                h264_baseline,
            },
        probed: decoders,
        device: decoders_device,
    } = decoders;
    // The sound device opens before connecting too, so the host is asked
    // for sound only when it can be played.
    let mut audio = Audio::open(args.no_audio || pace_network::audio_off_by_environment());
    // The display the window will open on: the app's, or the pointer's.
    let display = if args.full_resolution {
        None
    } else {
        facts.map(|(size, _, _)| size)
    };
    let display_scale = facts.map_or(100, |(_, scale, _)| scale);
    let screen_fps = facts.map_or(0, |(_, _, fps)| fps);
    let screen = display.map(|[w, h]| format!("{w}x{h}"));
    tracing::debug!("this screen is {screen:?} pixels at {display_scale}% and {screen_fps} Hz");
    let (bridge, events) = Bridge::new(wake::wake);
    let sink = Decoding::new(
        handoff.control.clone(),
        decoders,
        args.decoder,
        args.decode_threads,
        {
            let handoff = handoff.clone();
            move |fresh: Fresh<'_, '_>| handoff.take(fresh)
        },
    );
    let called = args.name.clone().unwrap_or_else(|| target.short());
    pace_protocol::text::know_names([called.as_str()]);
    let session = pace_client::native::connect(
        // What messages call it: the fleet's name, which the app passes,
        // or what was typed.
        called.clone(),
        target.name.clone(),
        ConnectOptions {
            device_name: hostname(),
            codecs: Vec::new(),
            hardware_codecs: Vec::new(),
            codecs_444: Vec::new(),
            h264_recovery: false,
            max_fps: args.fps,
            bitrate_kbps: args.bitrate,
            screen_fps,
            sound: audio.wanted(),
            display_width: display.map_or(0, |d| d[0]),
            display_height: display.map_or(0, |d| d[1]),
            display_scale,
            take_over: args.disconnect_others,
            second_screen: args.second_screen,
            picture: None,
            asked_codec: codec_asked.map(Into::into),
            wake: false,
        },
        Native {
            identity: Arc::new(identity),
            fleet,
            codecs,
            codecs_444,
            codecs_hw,
            scaled_hevc,
            h264_recovery,
            h264_baseline,
            gamepads: !args.no_gamepads,
            // In the viewer's data directory.
            remembered: Some(pace_client::monitors::Remembered::new(
                data_dir.join("monitors.json"),
            )),
            show: args
                .my_size
                .then_some(pace_protocol::monitor::Shown::Fitted),
            privacy: args.privacy.then_some(true),
            any_address: args.allow_any_address,
            loss: (args.simulate_loss, args.simulate_burst),
            guest: args.guest.clone().zip(args.guest_name.clone()),
            // The places the `pace` command keeps, which this viewer's
            // data folder is one of.
            waker: pace_client::native::Waker::at(
                (pace_network::standin::data_root()
                    .ok()
                    .map(|root| root.join("viewer"))
                    .as_deref()
                    != Some(data_dir))
                .then(|| data_dir.parent().map(Path::to_path_buf))
                .flatten(),
            ),
            agent: None,
        },
        bridge.clone(),
        Box::new(sink),
    );
    handoff.control.set_session(&session);
    // However this ends, the decoder closes before the caller goes on to
    // exit (`LetGo`).
    let _let_go = LetGo(session.clone(), handoff.control.clone());
    #[cfg(target_os = "linux")]
    display_lost::watch(&session, &handoff.control);
    audio.attach(&session);
    // Muted in the app's tab it came from (Pop Out): muted here too.
    if args.muted {
        audio.set_muted(true);
    }
    // A guest shares nothing with the computer.
    session.set_clipboard_shared(!args.no_clipboard && args.guest.is_none());
    session.set_controller_listener(Some(bridge));
    if let Some(preset) = args.picture {
        session.set_picture_preset(preset);
    }
    metered::follow(&session, args.metered);
    // While the host answers: the window, hidden, with its renderer, so it
    // is ready for the first picture.
    #[cfg(windows)]
    let shell = opened;
    #[cfg(not(windows))]
    let shell = window::Shell::open(&args, opened, decoders_device.wait())?;

    // This thread shows the pictures.
    pace_network::frame_path::raise(pace_network::frame_path::Work::Picture);
    // Nothing is shown until the host has answered: the window stays
    // hidden.
    let mut patience = Duration::from_secs(15);
    let mut first_words = None;
    let info = loop {
        match events.recv_timeout(patience) {
            Ok(Event::State(SessionState::Connected { info })) => break info,
            // The host is waiting on its owner, or the computer is being
            // woken: each gives up itself, and says so meanwhile.
            Ok(Event::State(SessionState::Connecting { title, message })) => {
                let words = format!("{title} {message}");
                if first_words.get_or_insert_with(|| words.clone()) != &words {
                    patience = Duration::from_secs(130);
                    tracing::info!("{words}");
                    eprintln!("{words}");
                    report::say("asking", &message);
                }
            }
            Ok(Event::State(SessionState::Ended {
                kind: EndKind::Full { on },
                ..
            })) => return Err(Full(on, session.fleet_member()).into()),
            Ok(Event::State(SessionState::Ended {
                kind: EndKind::NotInFleet,
                panel,
                ..
            })) if panel.title.starts_with("This device") => anyhow::bail!(
                "This device is in no fleet yet. Create a fleet (`pace create`) or join one \
                 (`pace join`), then open it again"
            ),
            Ok(Event::State(SessionState::Ended { panel, .. })) => {
                return Err(Couldnt(panel, called).into());
            }
            Ok(_) => {}
            Err(_) => anyhow::bail!("Couldn't connect: no answer from {}", target.name),
        }
    };
    // What the host sends and what decodes it: the decode thread says, a
    // moment after the host answered.
    let started = handoff
        .control
        .wait_started(Duration::from_secs(5))
        .with_context(|| match handoff.control.take_failure() {
            Some(why) => why,
            None => "Couldn't start the video decoder".to_owned(),
        })?;
    // A stream that began before the GPU decoder was found is in software
    // for its first pictures: the window presents with the device that
    // takes over, as it does while a GPU decoder starts.
    let started = match decoders_device.wait() {
        Some(device) if started.device.is_none() => pipeline::Started {
            backend: device.backend(),
            device: Some(device),
            ..started
        },
        _ => started,
    };
    if let Some(member) = &info.fleet_member {
        tracing::info!("{} is {member} in this device's fleet", target.name);
    }
    tracing::info!(
        "connected to {}: {}x{} at {} fps, {} kbps, {} {}{}",
        window::shown_name(&info),
        info.width,
        info.height,
        info.fps,
        info.bitrate_kbps,
        started.codec.label(),
        started.chroma.label(),
        if info.encoder.is_empty() {
            String::new()
        } else {
            format!(", encoded by {}", info.encoder)
        }
    );
    audio.connected(info.sound_off.clone());

    let args = ConnectArgs {
        data_dir: Some(data_dir.to_path_buf()),
        ..args
    };
    let outcome = window::run(
        shell, &args, &info, &started, &handoff, &session, &mut audio, &events,
    )?;

    // The window is gone. Say goodbye to the host and wait for that to go
    // out: a process that exits drops the session where it stands, and the
    // host would be left waiting for a viewer that had already left.
    session.close();
    session.finish_last_pictures();
    let said = std::time::Instant::now();
    while said.elapsed() < Duration::from_secs(1) {
        if let Ok(Event::State(SessionState::Ended { .. })) =
            events.recv_timeout(Duration::from_millis(50))
        {
            break;
        }
    }
    // And for the decoder to close, on the thread that ran it.
    handoff.control.wait_ended(Duration::from_secs(2));

    let mut report = outcome.stats.report();
    report.first_decodes = handoff.control.first_decodes();
    eprintln!(
        "{} frames in {:.1} s ({:.1} fps, {:.0} kbps). End to end p50 {:.1} ms, p99 {:.1} ms.",
        report.frames_presented,
        report.seconds,
        report.fps,
        report.video_kbps,
        report.end_to_end_ms.p50,
        report.end_to_end_ms.p99
    );
    if let Some(summary) = session.audio_summary().filter(|_| audio.wanted()) {
        eprintln!("{summary}");
    }
    if let Some(path) = &args.stats_json {
        fs::write(path, serde_json::to_string_pretty(&report)?)
            .with_context(|| format!("couldn't write {}", path.display()))?;
    }
    if let Some(disconnect_others) = outcome.again {
        return Err(Again { disconnect_others }.into());
    }
    Ok(outcome.ended)
}

/// Windows: the window first, hidden, and the decoders tried on its
/// renderer's own Direct3D 11 device, so the decoder that starts is the one
/// the window draws from, with no move to it and no second keyframe. Where
/// that device decodes nothing, they are found as everywhere else.
#[cfg(windows)]
fn window_then_decoders(
    args: &ConnectArgs,
    opening: window::Opening,
) -> anyhow::Result<(decode::Decoders, window::Shell)> {
    let shell = window::Shell::open(args, opening, None)?;
    let wanted = matches!(
        args.decoder,
        decode::Backend::Auto | decode::Backend::D3d11va
    ) && args.present == Present::Auto
        && !args.beacon;
    let on_renderer = shell
        .renderer_device()
        .filter(|_| wanted)
        .and_then(
            |device| match decode::Decoders::probe_on(device, args.decode_threads) {
                Ok(found) => {
                    tracing::info!(
                        "decoding with {:?} on the window's own GPU device: {}",
                        found.backend(),
                        found.describe()
                    );
                    Some(found)
                }
                Err(e) => {
                    tracing::info!(
                        "the window's GPU device does not decode ({e:#}); trying others"
                    );
                    None
                }
            },
        );
    let decoders = match on_renderer {
        Some(found) => found,
        None => pipeline::probe(args.decoder, args.decode_threads)
            .context("Couldn't start the video decoder")?,
    };
    Ok((decoders, shell))
}

/// This computer's name, for the host's log and its "who is connected".
fn hostname() -> String {
    pace_network::hostname().unwrap_or_else(|| "viewer".to_owned())
}
