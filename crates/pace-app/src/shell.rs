//! A terminal's session in the drawer: the shared tab
//! (`pace_ssh::terminal`, which the phone runs too) reaching its computer
//! over the tailnet or the local network. Everything runs on the background
//! runtime; the drawer only locks the terminal to draw it and sends keys,
//! pastes and sizes, so a flood of output (`yes`, a large `cat`) never
//! waits on the interface, nor it on them.
//!
//! Each tab asks its computer for a kept shell (`pace_ssh::kept`), which
//! the host keeps running when the connection goes away. A tab whose
//! connection drops (the laptop slept, the network changed, the host's
//! tailnet path moved) reconnects by itself and attaches again, getting
//! the screen back from the host; closing a tab leaves its shell running
//! there, and only Close and End Shell ends it.

use crate::{ops::Env, theme};
use pace_cli::reach::Unreachable;
use pace_ssh::{
    client::Answer,
    place::{self, Pending, Place, Reached},
    terminal,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

pub use pace_ssh::terminal::{Grid, SizeTaken, State, Terminal};
pub use pace_ssh::words::{Ending, ending, now, sentence, ssh_off};

/// Whether a terminal's bell flashes it (Settings).
static BELL: AtomicBool = AtomicBool::new(true);

/// Sets whether a terminal's bell flashes its tab, from Settings.
pub fn set_bell(on: bool) {
    BELL.store(on, Ordering::Relaxed);
}

/// One computer of the fleet, as this device reaches it: by the roster's
/// address or where it says it is on the local network, on its SSH port.
pub struct Reach {
    env: Env,
    member: String,
    port: u16,
    /// Which theme's colors answer a program asking for them.
    dark: AtomicBool,
    /// When a program last rang the bell, in milliseconds since the app's
    /// clock began; 0 for never.
    rang: AtomicU64,
}

/// Milliseconds on one clock for the whole app.
fn clock_ms() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
        + 1
}

impl Reach {
    pub fn new(env: &Env, member: &str, port: u16) -> Arc<Self> {
        Arc::new(Self {
            env: env.clone(),
            member: member.to_owned(),
            port,
            dark: AtomicBool::new(theme::palette(&env.ctx).dark),
            rang: AtomicU64::new(0),
        })
    }
}

impl Place for Reach {
    fn member(&self) -> &str {
        &self.member
    }

    fn reach(&self) -> Pending<'_, Result<Reached, (Ending, bool)>> {
        Box::pin(async move {
            let mut fleet = self.env.paths.fleet().map_err(|e| {
                let e = ending(
                    "Couldn't read your fleet",
                    sentence(&format!("{e:#}")),
                    true,
                );
                (e, false)
            })?;
            let viewer = self.env.paths.viewer().map_err(|e| {
                let e = ending(
                    "Couldn't read this device's key",
                    sentence(&format!("{e:#}")),
                    true,
                );
                (e, false)
            })?;
            // Where this device was told the computer is (Set Address).
            pace_cli::with_set_addresses(&self.env.paths, &mut fleet);
            let resolver = self.env.resolver();
            let (name, stream) = pace_cli::reach::reach(&fleet, &self.member, self.port, &resolver)
                .await
                .map_err(|e| {
                    // No computer of this fleet: the phones' words.
                    if fleet.roster.member(&self.member).is_none() {
                        return (pace_ssh::words::not_in_fleet(&self.member), false);
                    }
                    let transient = !matches!(e, Unreachable::NotAHost(_));
                    (unreachable(&self.member, e), transient)
                })?;
            Ok(Reached {
                name,
                roster: fleet.roster.clone(),
                identity: viewer,
                stream,
            })
        })
    }

    fn changed(&self) {
        self.env.ctx.request_repaint();
    }

    fn bell(&self) {
        if BELL.load(Ordering::Relaxed) {
            self.rang.store(clock_ms(), Ordering::Relaxed);
            self.env.ctx.request_repaint();
        }
    }

    fn roster_now(&self) -> Option<pace_network::fleet::Roster> {
        self.env.paths.fleet().ok().map(|f| f.roster)
    }

    fn color(&self, index: usize) -> [u8; 3] {
        let c = theme::terminal_rgb(self.dark.load(Ordering::Relaxed), index);
        [c.r(), c.g(), c.b()]
    }
}

/// One tab: a terminal and the session writing into it.
pub struct Session {
    pub member: String,
    pub port: u16,
    pub term: Terminal,
    reach: Arc<Reach>,
    inner: terminal::Session,
}

impl Session {
    /// Starts a session to `member`'s SSH port at `grid`'s size: a new
    /// kept shell, or, given `attach`, the kept shell of that name (a tab
    /// the app had open when it last closed).
    pub fn start(
        env: &Env,
        rt: &tokio::runtime::Runtime,
        member: &str,
        port: u16,
        grid: Grid,
        attach: Option<String>,
        dir: Option<String>,
    ) -> Self {
        let reach = Reach::new(env, member, port);
        let inner = terminal::Session::start(reach.clone(), rt.handle(), grid, attach, dir);
        Self {
            member: member.to_owned(),
            port,
            term: inner.term.clone(),
            reach,
            inner,
        }
    }

    /// The kept shell's name, while the host keeps it.
    pub fn kept_name(&self) -> Option<String> {
        self.inner.kept_name()
    }

    /// Connects again in the same tab: attaches to its kept shell again,
    /// or starts a new one under what the screen showed when that one is
    /// gone.
    pub fn reconnect(&mut self, _env: &Env, _rt: &tokio::runtime::Runtime) {
        self.inner.reconnect();
    }

    pub fn send(&self, bytes: impl Into<Vec<u8>>) {
        self.inner.send(bytes);
    }

    pub fn resize(&mut self, grid: Grid) {
        self.inner.resize(grid);
    }

    pub fn state(&self) -> State {
        self.inner.state()
    }

    /// How far through its flash the bell is, from 1 down to 0; `None`
    /// when no flash is showing.
    pub fn bell_flash(&self) -> Option<f32> {
        const FLASH_MS: u64 = 180;
        let rang = self.reach.rang.load(Ordering::Relaxed);
        if rang == 0 {
            return None;
        }
        let age = clock_ms().saturating_sub(rang);
        (age < FLASH_MS).then_some(1.0 - age as f32 / FLASH_MS as f32)
    }

    /// Another device's size in use on this tab's kept shell.
    pub fn size_taken(&self) -> Option<SizeTaken> {
        self.inner.size_taken()
    }

    /// Use This Size: the shell takes this device's size again.
    pub fn take_size(&self) {
        self.inner.take_size();
    }

    /// Follows what Settings changed (the scrollback).
    pub fn apply_settings(&self) {
        self.inner.apply_settings();
    }

    /// The handle to the name of this tab's kept shell, for a rename that
    /// finishes after the tab may have moved.
    pub fn keep(&self) -> Arc<std::sync::Mutex<terminal::Keep>> {
        self.inner.keep.clone()
    }

    /// Which theme's colors answer a program asking for one.
    pub fn set_dark(&self, dark: bool) {
        self.reach.dark.store(dark, Ordering::Relaxed);
    }
}

/// Why it could not connect, in words for the drawer.
pub(crate) fn unreachable(name: &str, e: Unreachable) -> Ending {
    match e {
        Unreachable::SshOff { .. } => Ending {
            port_closed: true,
            ..ssh_off(name)
        },
        Unreachable::Offline { why, .. } => ending(
            format!("{name} isn't answering"),
            format!(
                "{name} didn't answer ({why}). Check that it's on, and that both are on \
                 Tailscale, or on the same network with Local Network on there. Then reconnect."
            ),
            true,
        ),
        Unreachable::NotFound(why) => ending(
            format!("Couldn't find {name}"),
            format!(
                "{why}. Check that Tailscale is connected on this device, or that you're on the \
                 same network as {name} with Local Network on there."
            ),
            true,
        ),
        // Not a computer of this fleet: no try reaches it, so the tab
        // offers Close.
        Unreachable::NotAHost(why) => Ending {
            removed: true,
            ..ending(format!("Can't Open {name}"), sentence(&why), true)
        },
    }
}

/// Calls the kept shell `name` on `member` by `new` from now on.
pub async fn rename_kept(
    env: &Env,
    member: &str,
    port: u16,
    name: &str,
    new: &str,
) -> Result<(), String> {
    place::rename_kept(&*Reach::new(env, member, port), name, new).await
}

/// Sends a kept-shell request that runs no shell (`list`, `end NAME`)
/// to `member`. An error is a sentence for the person.
pub async fn kept_request(
    env: &Env,
    member: &str,
    port: u16,
    request: &str,
) -> Result<Answer, String> {
    place::kept_request(&*Reach::new(env, member, port), request).await
}
