//! Keeps the computer's display awake while someone is sent its picture.
//!
//! A computer nobody touches turns its monitors off or starts a screen
//! saver, and a viewer that opens it then would see black until its person
//! moved the mouse. An AI agent's look sends no input at all. So when a
//! viewer starts to want pictures (its session opens, or a hidden stream is
//! shown again) the display is woken and a running screen saver ended
//! first, and while any viewer wants them neither comes back.
//!
//! - **A lock stays a lock.** Every way here is what moving the mouse
//!   does, or less: a locked computer lights its lock screen. Nothing here
//!   asks a desktop to end its lock.
//! - **No input that does anything.** Where a system offers no call for it,
//!   the pointer is moved by nothing, or by a pixel and back.
//! - **Asleep means every monitor.** Pace Remote's own privacy screen and
//!   One Screen turn monitors off on purpose: while either is on
//!   ([`blanked`]) nothing is woken, and a desktop with any monitor lit is
//!   not asleep.
//! - **Let go with the process.** What holds the display is a connection
//!   or a request the system drops when the process ends, however it ends.
//!
//! Each picture has a [`Keeper`]: a thread of its own, since a desktop may
//! take a while to answer and the frame path waits for nothing. The
//! platform's [`Display`] does the work where the desktop is: in this
//! process, or for a system service in a helper in the desktop's session
//! ([`helper_job`]).

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux::Display;
#[cfg(target_os = "linux")]
pub use linux::session_locked;
#[cfg(target_os = "macos")]
use macos::Display;
#[cfg(windows)]
use windows::Display;

use crate::{
    platform::Screen,
    windows::wire::{self, Reply, Request},
};
use std::{
    io::{Read, Write},
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

/// How long a display may take to light, and a screen saver to go: a
/// monitor needs a second or two to come out of standby.
const LIGHTS_IN: Duration = Duration::from_secs(4);
/// What the desktop gets to draw itself again once it is lit, so that the
/// first picture taken is of it and not of the black before it.
pub const REPAINT: Duration = Duration::from_millis(300);
/// The longest a viewer's picture waits for all of it.
pub const LONGEST: Duration = Duration::from_secs(6);
/// How often what needs it is renewed while the display is held: well
/// inside the shortest idle time a desktop offers, a minute.
const RENEW: Duration = Duration::from_secs(20);

/// The pictures that blank the computer's own monitors on purpose now, by
/// number.
static BLANKED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// Says whether `picture` has the privacy screen or One Screen on: no
/// picture of this host wakes the monitors meanwhile.
pub fn blanked(picture: u64, on: bool) {
    let mut list = BLANKED.lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|p| *p != picture);
    if on {
        list.push(picture);
    }
}

fn may_wake() -> bool {
    BLANKED.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// What came of waking the display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Woken {
    /// It was asleep or a screen saver was running, and it was woken.
    pub was_asleep: bool,
    /// How long nobody had touched the computer before that, which its
    /// idle counter no longer says ([`crate::display::join`]).
    pub idle: Option<Duration>,
}

enum Job {
    Wanted {
        /// The capture has not opened yet.
        opening: bool,
        done: tokio::sync::oneshot::Sender<()>,
    },
    Unwanted,
}

/// One picture's hold on the display.
pub struct Keeper {
    jobs: mpsc::Sender<Job>,
}

impl Keeper {
    pub fn start(screen: &Screen) -> Self {
        let (jobs, queue) = mpsc::channel();
        let screen = screen.clone();
        // Without the thread every wait ends at once, and the picture is
        // of the display as it is.
        let _ = std::thread::Builder::new()
            .name("awake".into())
            .spawn(move || keep(&queue, &screen));
        Self { jobs }
    }

    /// Someone starts to want pictures: the display wakes, and is held
    /// from then on. The answer comes once it shows the desktop (or its
    /// lock screen); wait for it no longer than [`LONGEST`].
    pub fn wanted(&self, opening: bool) -> tokio::sync::oneshot::Receiver<()> {
        let (done, woken) = tokio::sync::oneshot::channel();
        let _ = self.jobs.send(Job::Wanted { opening, done });
        woken
    }

    /// Nobody wants pictures now: the display may sleep.
    pub fn unwanted(&self) {
        let _ = self.jobs.send(Job::Unwanted);
    }
}

fn keep(queue: &mpsc::Receiver<Job>, screen: &Screen) {
    let mut held: Option<Display> = None;
    loop {
        let job = match held {
            Some(ref display) => queue.recv_timeout(display.renews_every()),
            None => queue
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
        };
        match job {
            Ok(Job::Wanted { opening, done }) => {
                let display = held.get_or_insert_with(|| Display::new(screen));
                if may_wake() {
                    let started = Instant::now();
                    let woken = display.wake(opening);
                    if woken.was_asleep {
                        tracing::info!(
                            "woke the display in {} ms: it was asleep, or showed a screen saver",
                            started.elapsed().as_millis()
                        );
                    }
                }
                display.hold();
                let _ = done.send(());
            }
            Ok(Job::Unwanted) => held = None,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(display) = &mut held {
                    display.renew();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Waits until the display is lit and shows no screen saver, then for the
/// desktop to draw itself. `asleep` looks again.
fn wait_until_lit(mut asleep: impl FnMut() -> bool) {
    let by = Instant::now() + LIGHTS_IN;
    while asleep() {
        if Instant::now() >= by {
            tracing::warn!("the display was asked to wake and is still dark");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(REPAINT);
}

/// The desktop's side for a system service, which has no desktop of its
/// own: a helper in the desktop's session wakes and holds the display, for
/// as long as the service keeps its connection open.
pub fn helper_job(
    input: &mut impl Read,
    out: &mut impl Write,
    screen: &Screen,
) -> anyhow::Result<()> {
    let mut display = Display::here(screen);
    let mut payload = Vec::new();
    loop {
        match wire::recv::<Request>(input, &mut payload)? {
            Request::Awake { wake } => {
                let woken = if wake {
                    display.wake(false)
                } else {
                    display.renew();
                    Woken::default()
                };
                display.hold();
                wire::send(
                    out,
                    &Reply::Awake {
                        was_asleep: woken.was_asleep,
                        idle_ms: woken.idle.map(|d| d.as_millis() as u64),
                    },
                    &[],
                )?;
                out.flush()?;
            }
            other => anyhow::bail!("the awake job was asked for {other:?}"),
        }
    }
}

/// What a helper answered, noted where this process keeps who touched the
/// computer last.
#[cfg_attr(not(any(windows, unix)), allow(dead_code))]
pub fn told(was_asleep: bool, idle_ms: Option<u64>) -> Woken {
    let idle = idle_ms.map(Duration::from_millis);
    if was_asleep {
        crate::display::join::waking(idle);
    }
    Woken { was_asleep, idle }
}

/// `pace doctor wake`: what a session does as it opens and while it lasts,
/// tried on this computer. After `after` seconds, for the person to let
/// the display sleep, it wakes the display, says what it found, holds it
/// for `seconds` and lets go.
pub fn try_out(screen: &Screen, after: u64, seconds: u64) {
    if after > 0 {
        println!(
            "In {after} s this wakes the display. Until then, turn it off or start its screen \
             saver, and leave the mouse and keyboard alone."
        );
        std::thread::sleep(Duration::from_secs(after));
    }
    let mut display = Display::new(screen);
    println!("Now: {}.", display.describe());
    let started = Instant::now();
    let woken = display.wake(false);
    println!(
        "{} ({} ms). Now: {}.",
        if woken.was_asleep {
            "It was asleep, and was asked to wake"
        } else {
            "It was awake, and nothing was done"
        },
        started.elapsed().as_millis(),
        display.describe()
    );
    display.hold();
    println!("Holding it awake for {seconds} s: it should not sleep or start a screen saver.");
    let until = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < until {
        std::thread::sleep(
            display
                .renews_every()
                .min(until.saturating_duration_since(Instant::now())),
        );
        display.renew();
    }
    println!("Now: {}. Let go.", display.describe());
}
