//! The jobs the owner's helper does for the system service, each over one
//! connection: a request, then its answer, in the framing the Windows
//! service's helpers use (`crate::windows::wire`). Every job runs as the
//! owner, with the owner's own rights and no more, on the owner's own
//! desktop when it needs one.
//!
//! A job reads requests until its connection closes, which is how the
//! service ends it. It never logs what a request carried.

use crate::{
    platform::{Clipboard, Focus, FocusWatcher, Screen, Sound, SoundCapture, SystemClipboard},
    windows::wire::{self, Reply, Request, failed},
};
use std::{
    io::{Read, Write},
    sync::atomic::{AtomicBool, Ordering},
};

/// A job done in a process of its own, with the owner's desktop in its
/// environment, as the helper's command line names it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize, serde::Deserialize,
)]
pub enum Desk {
    /// The screen: how the macOS service reads the owner's desktop, and
    /// how Linux's does when it cannot read the console itself.
    Capture,
    /// Input and the pointer's shape, through the owner's desktop (macOS).
    #[cfg(target_os = "macos")]
    Input,
    #[cfg(target_os = "macos")]
    Pointer,
    Clipboard,
    Sound,
    /// A viewer's microphone, as a PipeWire source in the owner's session
    /// (`crate::microphone`).
    #[cfg(target_os = "linux")]
    Microphone,
    /// Where the owner's keyboard focus is, for a phone's keyboard.
    Focus,
    /// What is being dragged on the owner's desktop (`crate::drag`).
    Drag,
    /// Waking the owner's display and holding it awake (`crate::awake`).
    Awake,
    /// How the owner's desktop arranges its monitors.
    #[cfg(target_os = "linux")]
    Layout,
}

impl Desk {
    pub fn name(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            #[cfg(target_os = "macos")]
            Self::Input => "input",
            #[cfg(target_os = "macos")]
            Self::Pointer => "pointer",
            Self::Clipboard => "clipboard",
            Self::Sound => "sound",
            #[cfg(target_os = "linux")]
            Self::Microphone => "microphone",
            Self::Focus => "focus",
            Self::Drag => "drag",
            Self::Awake => "awake",
            #[cfg(target_os = "linux")]
            Self::Layout => "layout",
        }
    }
}

/// The owner's desktop, as this process's environment names it.
pub(super) fn screen() -> Screen {
    #[cfg(target_os = "linux")]
    {
        Screen {
            data_dir: pace_network::standin::data_root()
                .ok()
                .map(|r| r.join("host")),
            ..Screen::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        Screen::default()
    }
}

/// `pace-host helper-job <job>`: serves one job on standard input and
/// output.
pub fn run(job: Desk) -> anyhow::Result<()> {
    let mut input = std::io::stdin();
    let mut out = std::io::BufWriter::with_capacity(1 << 16, std::io::stdout());
    let served = match job {
        Desk::Capture => super::desk::capture(&mut input, &mut out),
        #[cfg(target_os = "macos")]
        Desk::Input => super::desk::inject(&mut input, &mut out),
        #[cfg(target_os = "macos")]
        Desk::Pointer => super::desk::pointer(input, out),
        Desk::Clipboard => clipboard(&mut input, &mut out),
        Desk::Sound => sound(&mut input, &mut out),
        #[cfg(target_os = "linux")]
        Desk::Microphone => crate::microphone::helper_job(&mut input, &mut out),
        Desk::Focus => focus(input, out),
        Desk::Drag => crate::drag::helper_job(&mut input, &mut out, &screen()),
        Desk::Awake => crate::awake::helper_job(&mut input, &mut out, &screen()),
        #[cfg(target_os = "linux")]
        Desk::Layout => layout(&mut input, &mut out),
    };
    ended(served)
}

/// A closed connection is the ordinary end of a job.
pub fn ended(served: anyhow::Result<()>) -> anyhow::Result<()> {
    match served {
        Err(e)
            if e.downcast_ref::<std::io::Error>().is_some_and(|io| {
                matches!(
                    io.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionReset
                )
            }) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// Sends where the focus is until the connection closes. A desktop that
/// cannot tell ends the job, and the session goes on without hints.
fn focus(mut input: impl Read + Send + 'static, mut out: impl Write) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    match wire::recv::<Request>(&mut input, &mut payload)? {
        Request::Watch => {}
        other => anyhow::bail!("the focus job was asked for {other:?}"),
    }
    wire::end_on_hangup(input);
    let stop = AtomicBool::new(false);
    Focus::for_screen(&screen())?.watch(&stop, |focused| {
        let sent = wire::send(&mut out, &Reply::Focus(focused), &[]).is_ok();
        if !sent {
            stop.store(true, Ordering::Relaxed);
        }
        sent
    })
}

/// Says how the owner's desktop arranges its monitors, each time it is
/// asked. An X11 desktop has nothing to add: the service reads that from
/// the framebuffer. A Wayland desktop that would not say answers that it
/// cannot, and so does a job that was started with no desktop to ask; that
/// one ends there, so that the next is started with the desktop's
/// environment as it is then.
#[cfg(target_os = "linux")]
fn layout(input: &mut impl Read, out: &mut impl Write) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let x11 = std::env::var_os("DISPLAY").is_some();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::Layout => {}
            other => anyhow::bail!("the layout job was asked for {other:?}"),
        }
        let places = if wayland {
            crate::display::desk::places(crate::wayland::desktop())
                .inspect_err(|e| tracing::debug!("cannot read the desktop's arrangement: {e:#}"))
                .ok()
        } else if x11 {
            Some(Vec::new())
        } else {
            None
        };
        wire::send(out, &Reply::Layout(places), &[])?;
        out.flush()?;
        if !wayland && !x11 {
            return Ok(());
        }
    }
}

fn clipboard(input: &mut (impl Read + Send), out: &mut (impl Write + Send)) -> anyhow::Result<()> {
    crate::clipboard::helper_job(input, out, || Clipboard::for_screen(&screen()))
}

fn sound(input: &mut impl Read, out: &mut impl Write) -> anyhow::Result<()> {
    let mut capture: Option<(Sound, Vec<f32>)> = None;
    let mut payload = Vec::new();
    let mut bytes = Vec::new();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::OpenSound {
                source,
                frame_samples,
            } => {
                // A frame is a few hundred samples; a length from the
                // other side is still not taken on trust.
                let frame_samples = frame_samples.clamp(1, 48_000);
                let reply = match Sound::open(source.as_deref(), frame_samples) {
                    Ok(opened) => {
                        let describe = opened.describe();
                        capture = Some((opened, vec![0.0; frame_samples * 2]));
                        Reply::Sound { describe }
                    }
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::ReadSound => {
                let Some((capture, frame)) = &mut capture else {
                    wire::send(out, &Reply::Frame { age_us: None }, &[])?;
                    continue;
                };
                match capture.read(frame) {
                    Ok(Some(age)) => {
                        bytes.clear();
                        bytes.extend(frame.iter().flat_map(|s| s.to_le_bytes()));
                        wire::send(
                            out,
                            &Reply::Frame {
                                age_us: Some(age.as_micros() as u64),
                            },
                            &bytes,
                        )?;
                    }
                    Ok(None) => wire::send(out, &Reply::Frame { age_us: None }, &[])?,
                    Err(e) => wire::send(out, &failed(&e), &[])?,
                }
            }
            other => anyhow::bail!("the sound job was asked for {other:?}"),
        }
    }
}

/// The owner's files: a file a viewer dropped, saved in the owner's
/// Downloads. The service has checked the name and the size; this does the
/// reading and writing as the owner, so the system's own permissions
/// decide what can be reached.
pub fn files(input: &mut impl Read, out: &mut impl Write) -> anyhow::Result<()> {
    let mut open: Option<(std::path::PathBuf, std::fs::File)> = None;
    let mut payload = Vec::new();
    loop {
        let request = wire::recv::<Request>(input, &mut payload)?;
        // A viewer fetching what it dragged out of the picture.
        if let Some((reply, bytes)) = crate::drag::answer(&request) {
            wire::send(out, &reply, &bytes)?;
            continue;
        }
        let reply = match request {
            Request::FileRoom => match crate::files::downloads_dir() {
                Some(dir) => Reply::Room {
                    free: crate::files::free_space_of(&dir),
                    folder: dir.display().to_string(),
                },
                None => Reply::Failed {
                    message: "this host has no Downloads folder".to_owned(),
                    ours: false,
                },
            },
            Request::FolderMake { folder } => match crate::files::make_in_downloads(&folder) {
                Ok(path) => Reply::Created {
                    path: path.display().to_string(),
                },
                Err(e) => failed(&e),
            },
            Request::FileCreate { name, folder } => {
                // The service checked the name and folders; they are
                // checked here too, where the file is made.
                let created = crate::files::create_in_downloads(&name, &folder);
                match created {
                    Ok((path, file)) => {
                        let told = path.display().to_string();
                        open = Some((path, file));
                        Reply::Created { path: told }
                    }
                    Err(e) => failed(&e),
                }
            }
            Request::FileWrite => match &mut open {
                Some((_, file)) => match file.write_all(&payload) {
                    Ok(()) => Reply::Done { desktop: None },
                    Err(e) => failed(&anyhow::Error::from(e).context("cannot write the file")),
                },
                None => Reply::Failed {
                    message: "no file is open".to_owned(),
                    ours: false,
                },
            },
            Request::FileDone => {
                let flushed = open.take().map(|(_, file)| file.sync_all());
                match flushed {
                    Some(Err(e)) => {
                        failed(&anyhow::Error::from(e).context("cannot write the file"))
                    }
                    _ => Reply::Done { desktop: None },
                }
            }
            Request::FileAbort => {
                // Nothing half-written is left behind.
                if let Some((path, file)) = open.take() {
                    drop(file);
                    let _ = std::fs::remove_file(path);
                }
                Reply::Done { desktop: None }
            }
            other => anyhow::bail!("the files job was asked for {other:?}"),
        };
        wire::send(out, &reply, &[])?;
    }
}
