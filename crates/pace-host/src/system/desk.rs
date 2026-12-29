//! The desktop jobs of the owner's helper: the owner's screen, and on a
//! Mac input and the pointer too, which that service reads through the
//! owner's helper (and the login window's). Linux's service reads its
//! screens itself, and asks for this only where it cannot.

use super::jobs::screen;
use crate::{
    platform::{Capture, ScreenCapture},
    windows::wire::{self, CaptureInfo, Reply, Request, area_wire, failed, piece_wire, send_grab},
};
#[cfg(target_os = "macos")]
use crate::{
    platform::{Input, InputInjector, Pointer, PointerWatcher},
    windows::wire::{area_of, piece_of},
};
#[cfg(target_os = "macos")]
use anyhow::Context;
#[cfg(target_os = "macos")]
use pace_protocol::input::InputDecoder;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    io::{Read, Write},
    time::{Duration, Instant},
};

fn info(c: &Capture) -> CaptureInfo {
    CaptureInfo {
        describe: c.describe(),
        width: c.width(),
        height: c.height(),
        area: area_wire(c.area()),
        monitors: c.monitors(),
        pieces: c.pieces().iter().map(piece_wire).collect(),
        epoch: c.monitors_epoch(),
        // The picture crosses to the service in system memory here, so no
        // encoder reads it in place on a GPU.
        gpu: None,
    }
}

/// Opens the screen, or says why not. On a Mac a program without the
/// Screen Recording permission says so in the service's words, and tries
/// only once for each build (`mac::ask_once`).
fn open(capture: &mut Option<Capture>, screen: &crate::platform::Screen) -> Reply {
    #[cfg(target_os = "macos")]
    let unrecordable = super::mac::unrecordable();
    #[cfg(target_os = "macos")]
    if let Some(why) = &unrecordable
        && !super::mac::ask_once()
    {
        return Reply::Failed {
            message: why.clone(),
            ours: true,
        };
    }
    match Capture::for_screen(screen) {
        Ok(opened) => {
            let told = Reply::Capture {
                info: info(&opened),
                desktop: None,
            };
            *capture = Some(opened);
            told
        }
        #[cfg(target_os = "macos")]
        Err(_) if unrecordable.is_some() => Reply::Failed {
            message: unrecordable.unwrap_or_default(),
            ours: true,
        },
        Err(e) => failed(&e),
    }
}

/// What the service is told of the pointer in this helper's picture. On
/// Linux a Wayland desktop's screencast says where the pointer is on each
/// screen it streams, a made one too, and its shape at that screen's
/// scale; the service's own reading of the pointer plane knows nothing of
/// a screen the desktop made. A Mac's service has a pointer job of its own.
struct Told {
    #[cfg(target_os = "linux")]
    place: Option<crate::platform::Place>,
    #[cfg(target_os = "linux")]
    lane: crate::wayland::sharing::Lane,
    /// What was said last: the place, and which session's shape.
    #[cfg(target_os = "linux")]
    at: Option<(f64, f64)>,
    #[cfg(target_os = "linux")]
    shape: Option<(usize, u64)>,
}

/// How often a wait looks at the pointer: about a frame at 60 Hz.
#[cfg(target_os = "linux")]
const POINTER_EVERY: Duration = Duration::from_millis(16);

impl Told {
    #[cfg(target_os = "linux")]
    fn new(screen: &crate::platform::Screen) -> Self {
        use crate::platform::PointerPlace;
        Self {
            place: crate::platform::Place::for_screen(screen).ok(),
            lane: screen.lane.clone(),
            at: None,
            shape: None,
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn new(_: &crate::platform::Screen) -> Self {
        Self {}
    }

    /// Waits for the picture to change until `deadline`, coming back
    /// sooner when the pointer moved or changed shape: whether the picture
    /// changed, what is new of the pointer, and its new shape's pixels.
    fn wait(
        &mut self,
        capture: &mut Capture,
        deadline: Instant,
    ) -> anyhow::Result<(bool, Option<wire::HelperPointer>, Vec<u8>)> {
        #[cfg(not(target_os = "linux"))]
        return Ok((capture.wait_for_change(deadline)?, None, Vec::new()));
        #[cfg(target_os = "linux")]
        loop {
            let step = (Instant::now() + POINTER_EVERY).min(deadline);
            let changed = capture.wait_for_change(step)?;
            let (news, shape) = self.news(capture.area());
            if changed || news.is_some() || Instant::now() >= deadline {
                return Ok((changed, news, shape));
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn news(
        &mut self,
        area: crate::platform::DesktopArea,
    ) -> (Option<wire::HelperPointer>, Vec<u8>) {
        use crate::platform::{PointerAt, PointerPlace};
        use pace_protocol::control::Control;
        let at = self.place.as_mut().and_then(|p| p.at()).map(|at| match at {
            PointerAt::Desktop(x, y) => (
                (x - area.left) as f64 / area.width.max(1) as f64,
                (y - area.top) as f64 / area.height.max(1) as f64,
            ),
            PointerAt::Picture(x, y) => (x, y),
        });
        let at = (at.is_some() && at != self.at).then(|| {
            self.at = at;
            at
        });
        let mut pixels = Vec::new();
        let mut shape = None;
        if let Some(session) = self.lane.current() {
            let state = session
                .cursor
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let seen = (std::sync::Arc::as_ptr(&session) as usize, state.0);
            if state.0 != 0 && self.shape != Some(seen) {
                self.shape = Some(seen);
                if let Some(Control::Cursor {
                    width,
                    height,
                    hot_x,
                    hot_y,
                    rgba,
                }) = &state.1
                {
                    shape = Some((*width, *height, *hot_x, *hot_y));
                    pixels.clone_from(rgba);
                }
            }
        }
        let news = (at.is_some() || shape.is_some()).then(|| wire::HelperPointer {
            at: at.flatten(),
            shape,
        });
        (news, pixels)
    }
}

pub fn capture(input: &mut impl Read, out: &mut impl Write) -> anyhow::Result<()> {
    // The service is handed pixels (`info`'s `gpu: None`).
    #[cfg(target_os = "linux")]
    crate::encode::dmabuf::shared_memory_only();
    let mut capture: Option<Capture> = None;
    // Whether the service asked for the pointer in the picture: kept for a
    // capture opened again.
    let mut draws_pointer = false;
    let mut payload = Vec::new();
    // The capture's input and pointer follow this screen's session.
    let screen = screen();
    let mut pointer = Told::new(&screen);
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::Monitors => {
                let reply = match crate::display::list_monitors(&screen) {
                    Ok(monitors) => Reply::Monitors(monitors),
                    Err(e) => failed(&e),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::OpenCapture => {
                let reply = open(&mut capture, &screen);
                if draws_pointer && let Some(c) = &mut capture {
                    c.draw_pointer(true);
                }
                wire::send(out, &reply, &[])?;
            }
            Request::DrawPointer { on } => {
                draws_pointer = on;
                let drawn = capture.as_mut().is_some_and(|c| c.draw_pointer(on));
                wire::send(out, &Reply::PointerDrawn(drawn), &[])?;
            }
            Request::Wait { ms } => {
                let deadline = Instant::now() + Duration::from_millis(ms.into());
                let (reply, shape) = match &mut capture {
                    Some(c) => match pointer.wait(c, deadline) {
                        Ok((changed, news, shape)) => (
                            Reply::Waited {
                                changed,
                                resized: c.resized(),
                                epoch: c.monitors_epoch(),
                                desktop: None,
                                pointer: news,
                            },
                            shape,
                        ),
                        Err(e) => (failed(&e), Vec::new()),
                    },
                    None => (
                        failed(&anyhow::anyhow!("the screen is not open")),
                        Vec::new(),
                    ),
                };
                wire::send(out, &reply, &shape)?;
            }
            Request::Resize => {
                let reply = match &mut capture {
                    Some(c) => match c.resize() {
                        Ok(()) => Reply::Capture {
                            info: info(c),
                            desktop: None,
                        },
                        Err(e) => failed(&e),
                    },
                    None => failed(&anyhow::anyhow!("the screen is not open")),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::GrabAll => match &mut capture {
                Some(c) => send_grab(out, c.grab_all().map(Some))?,
                None => wire::send(out, &Reply::NoGrab, &[])?,
            },
            Request::GrabChanged => match &mut capture {
                Some(c) => send_grab(out, c.grab_changed())?,
                None => wire::send(out, &Reply::NoGrab, &[])?,
            },
            Request::Fit { width, height } => {
                // Whether it scales, then the screen as it is now: a
                // capture that scales has another size from here on.
                let reply = match &mut capture {
                    Some(c) => match c.fit_within((width, height)) {
                        Ok(scaled) => {
                            wire::send(out, &Reply::Changed(scaled), &[])?;
                            Reply::Capture {
                                info: info(c),
                                desktop: None,
                            }
                        }
                        Err(e) => failed(&e),
                    },
                    None => failed(&anyhow::anyhow!("the screen is not open")),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Show { shown } => {
                let reply = match &mut capture {
                    Some(c) => match c.show(&shown) {
                        Ok(changes) => Reply::Changed(changes),
                        Err(e) => failed(&e),
                    },
                    None => Reply::Changed(false),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Viewer {
                width,
                height,
                scale,
            } => {
                let viewer = crate::platform::ViewerScreen {
                    width,
                    height,
                    scale,
                };
                let reply = match &mut capture {
                    Some(c) => match c.set_viewer(viewer) {
                        Ok(changes) => Reply::Changed(changes),
                        Err(e) => failed(&e),
                    },
                    None => Reply::Changed(false),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Join {
                how,
                soft,
                private,
                injected_ms,
                before_ms,
            } => {
                let ms = |ms: Option<u64>| ms.map(std::time::Duration::from_millis);
                crate::display::join::told_input(ms(injected_ms), ms(before_ms));
                let reply = match &mut capture {
                    Some(c) => {
                        c.set_join(how, soft, private);
                        Reply::Capture {
                            info: info(c),
                            desktop: None,
                        }
                    }
                    None => failed(&anyhow::anyhow!("the screen is not open")),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::SomeoneHere {
                injected_ms,
                before_ms,
            } => {
                let ms = |ms: Option<u64>| ms.map(std::time::Duration::from_millis);
                crate::display::join::told_input(ms(injected_ms), ms(before_ms));
                let someone = capture.as_mut().is_none_or(|c| c.someone_here());
                wire::send(out, &Reply::SomeoneHere(someone), &[])?;
            }
            Request::OneScreen { on, sized, keep } => {
                let reply = match &mut capture {
                    Some(c) => {
                        c.set_one_screen(on.then_some(crate::display::one::Want { sized, keep }));
                        Reply::Capture {
                            info: info(c),
                            desktop: None,
                        }
                    }
                    None => failed(&anyhow::anyhow!("the screen is not open")),
                };
                wire::send(out, &reply, &[])?;
            }
            Request::Privacy { on } => {
                let reply = match &mut capture {
                    Some(c) => {
                        c.set_privacy(on);
                        Reply::Capture {
                            info: info(c),
                            desktop: None,
                        }
                    }
                    None => failed(&anyhow::anyhow!("the screen is not open")),
                };
                wire::send(out, &reply, &[])?;
            }
            other => anyhow::bail!("the capture job was asked for {other:?}"),
        }
    }
}

#[cfg(target_os = "macos")]
pub fn inject(input: &mut impl Read, out: &mut impl Write) -> anyhow::Result<()> {
    let mut injector: Option<Input> = None;
    let mut payload = Vec::new();
    loop {
        // The request's name is all that is ever logged or reported: an
        // `Inject` payload is what was typed.
        let reply = match wire::recv::<Request>(input, &mut payload)? {
            Request::OpenInput { area, pieces } => {
                match Input::for_screen(&screen(), area_of(area)) {
                    Ok(mut opened) => {
                        opened.set_area(area_of(area), pieces.iter().map(piece_of).collect());
                        injector = Some(opened);
                        Reply::Done { desktop: None }
                    }
                    Err(e) => failed(&e),
                }
            }
            // A guest's input is held at the picture's gate before it
            // reaches this helper; the flag is Windows' (its secure desktop).
            Request::Inject { .. } => {
                let injected = (|| {
                    let injector = injector.as_mut().context("the injector is not open")?;
                    let mut decoder = InputDecoder::default();
                    decoder.push(&payload);
                    while let Some(event) = decoder.next_event().map_err(|_| {
                        anyhow::anyhow!("the service sent input that does not parse")
                    })? {
                        injector.apply(&event)?;
                    }
                    injector.flush()
                })();
                // Nothing typed stays in this process's memory longer
                // than the injection took.
                payload.iter_mut().for_each(|b| *b = 0);
                match injected {
                    Ok(()) => Reply::Done { desktop: None },
                    Err(e) => failed(&e),
                }
            }
            Request::Release => {
                if let Some(injector) = &mut injector {
                    injector.release_all();
                }
                Reply::Done { desktop: None }
            }
            other => anyhow::bail!("the input job was asked for {other:?}"),
        };
        wire::send(out, &reply, &[])?;
    }
}

#[cfg(target_os = "macos")]
pub fn pointer(
    mut input: impl Read + Send + 'static,
    out: impl Write + Send,
) -> anyhow::Result<()> {
    let mut payload = Vec::new();
    match wire::recv::<Request>(&mut input, &mut payload)? {
        Request::Watch => {}
        other => anyhow::bail!("the pointer job was asked for {other:?}"),
    }
    // The service ends the watch by closing the connection.
    wire::end_on_hangup(input);
    let stop = AtomicBool::new(false);
    let watcher = Pointer::for_screen(&screen())?;
    let out = std::sync::Mutex::new(out);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            wire::tell_place(&stop, &out, || {
                crate::macos::input::pointer_in_picture()
                    .map(|(x, y)| crate::platform::PointerAt::Picture(x, y))
            });
        });
        let watched = watcher.watch(&stop, |cursor| {
            let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
            let sent = wire::send(&mut *out, &Reply::Cursor(Box::new(cursor)), &[]).is_ok();
            if !sent {
                stop.store(true, Ordering::Relaxed);
            }
            sent
        });
        stop.store(true, Ordering::Relaxed);
        watched
    })
}
