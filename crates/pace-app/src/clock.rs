//! The checks the app makes now and then while it stands open: its fleet's
//! files, Tailscale's list, which computers answer. They run beside the
//! window and not in its frames, and one that finds what the app already
//! shows wakes nothing: a window nobody touches, over a fleet where nothing
//! happens, draws nothing.
//!
//! The app says what it wants checked as what it shows changes ([`Wants`]);
//! [`Told`] keeps what it was last told of each.

use crate::{
    ops::{self, Env, Event},
    tailnet,
};
use pace_client::{Device, FleetMenu, FleetNotice, FleetPanels, LastPicture, LastSeen};
use pace_network::{Fingerprint, lock::Locked};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tokio::sync::Notify;

/// What is checked, each by one job at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Check {
    Load,
    Tailnet,
    Probe,
    Doctor,
    HostSettings,
    Updates,
}

const ALL: [Check; 6] = [
    Check::Load,
    Check::Tailnet,
    Check::Probe,
    Check::Doctor,
    Check::HostSettings,
    Check::Updates,
];

/// What there is to check, by what the app shows and what its fleet is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wants {
    /// The fleet has computers to ask whether they answer.
    pub computers: bool,
    /// This Computer is in front.
    pub this_computer: bool,
    /// Something shows whether this computer shares: the sidebar, the tray.
    pub sharing: bool,
    /// Settings is in front.
    pub settings: bool,
}

impl Wants {
    /// How often it is checked, if at all.
    fn every(&self, what: Check) -> Option<Duration> {
        let seconds = Duration::from_secs;
        match what {
            Check::Load => Some(seconds(3)),
            Check::Tailnet => Some(seconds(5)),
            Check::Probe => self
                .computers
                .then(|| Duration::from_millis(pace_client::kit::check_every_ms().into())),
            Check::Doctor => self.this_computer.then_some(seconds(30)),
            Check::HostSettings if self.this_computer => Some(seconds(5)),
            Check::HostSettings => self.sharing.then_some(seconds(15)),
            // It goes over the network: once when Settings opens, and on
            // Check for Updates.
            Check::Updates => self.settings.then_some(seconds(3600)),
        }
    }
}

#[derive(Default)]
struct State {
    wants: Wants,
    last: HashMap<Check, Instant>,
    running: HashSet<Check>,
}

/// The clock: a task of the app's runtime, which ends with it.
#[derive(Clone)]
pub struct Clock {
    state: Arc<Mutex<State>>,
    turned: Arc<Notify>,
    told: Arc<Told>,
}

impl Clock {
    pub fn start(rt: &tokio::runtime::Handle, env: Env, device: Option<Arc<Device>>) -> Self {
        let clock = Self {
            state: Default::default(),
            turned: Default::default(),
            told: env.told.clone(),
        };
        rt.spawn(clock.clone().run(env, device));
        clock
    }

    /// What there is to check now.
    pub fn want(&self, wants: Wants) {
        let mut state = self.state.locked();
        if state.wants != wants {
            state.wants = wants;
            self.turned.notify_one();
        }
    }

    /// Checks these at once, and tells the app whatever they find: someone
    /// waits for the answer.
    pub fn soon(&self, what: &[Check]) {
        self.told.expect(what);
        let mut state = self.state.locked();
        for what in what {
            state.last.remove(what);
        }
        self.turned.notify_one();
    }

    async fn run(self, env: Env, device: Option<Arc<Device>>) {
        loop {
            let mut next = Duration::MAX;
            {
                let mut state = self.state.locked();
                for what in ALL {
                    let Some(every) = state.wants.every(what) else {
                        continue;
                    };
                    if state.running.contains(&what) {
                        continue;
                    }
                    let left = state
                        .last
                        .get(&what)
                        .map_or(Duration::ZERO, |at| every.saturating_sub(at.elapsed()));
                    if !left.is_zero() {
                        next = next.min(left);
                        continue;
                    }
                    state.running.insert(what);
                    state.last.insert(what, Instant::now());
                    let (clock, env, device) = (self.clone(), env.clone(), device.clone());
                    tokio::spawn(async move {
                        // A check that ends in a bug still ends.
                        let _ = tokio::spawn(check(what, env, device)).await;
                        clock.state.locked().running.remove(&what);
                        clock.turned.notify_one();
                    });
                }
            }
            tokio::select! {
                () = self.turned.notified() => {}
                () = tokio::time::sleep(next.min(Duration::from_secs(3600))) => {}
            }
        }
    }
}

async fn check(what: Check, env: Env, device: Option<Arc<Device>>) {
    match what {
        Check::Load => {
            let _ = tokio::task::spawn_blocking(move || env.reload()).await;
        }
        Check::Tailnet => ops::tailnet(env).await,
        Check::Probe => ops::probe(env, device).await,
        Check::Doctor => ops::doctor(env).await,
        Check::HostSettings => ops::host_settings(env).await,
        Check::Updates => ops::update_check(env).await,
    }
}

/// What this device's files say of its fleet, with what the pages show of
/// it that the core words.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub snap: ops::Snapshot,
    pub last_seen: HashMap<String, LastSeen>,
    /// What the Fleet page offers and says; `None` without a core.
    pub pages: Option<Pages>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pages {
    pub menu: FleetMenu,
    pub notices: Vec<FleetNotice>,
    pub panels: FleetPanels,
    pub pictures: HashMap<String, LastPicture>,
}

/// How far apart two times a computer last answered read the same: they are
/// said in minutes.
const SAME_MINUTE: u64 = 60;

impl Loaded {
    pub fn read(env: &Env) -> Self {
        Self {
            snap: ops::load(&env.paths),
            last_seen: pace_client::last_seen::all(env.paths.fleet.path()),
            pages: env.device.get().map(|device| Pages {
                menu: device.fleet_menu(),
                notices: device.fleet_notices(),
                panels: device.fleet_panels(),
                pictures: device.last_pictures(),
            }),
        }
    }

    fn reads_as(&self, other: &Self) -> bool {
        let seen = |a: &LastSeen, b: &LastSeen| {
            a.at.abs_diff(b.at) < SAME_MINUTE
                && *a
                    == LastSeen {
                        at: a.at,
                        ..b.clone()
                    }
        };
        self.snap == other.snap
            && self.pages == other.pages
            && self.last_seen.len() == other.last_seen.len()
            && self
                .last_seen
                .iter()
                .all(|(name, a)| other.last_seen.get(name).is_some_and(|b| seen(a, b)))
    }
}

pub type Probed = HashMap<Fingerprint, Result<ops::Probe, String>>;

/// Whether two answers show the same: a delay is shown in whole
/// milliseconds.
fn probed_alike(a: &Probed, b: &Probed) -> bool {
    a.len() == b.len()
        && a.iter().all(|(host, a)| match (a, b.get(host)) {
            (Ok(a), Some(Ok(b))) => {
                a.services == b.services && a.way == b.way && a.rtt.as_millis() == b.rtt.as_millis()
            }
            (Err(a), Some(Err(b))) => a == b,
            _ => false,
        })
}

/// What the app was last told of each check. Everything that tells it goes
/// through here (`Env::send`), so an answer is weighed against what the app
/// truly holds.
#[derive(Default)]
pub struct Told(Mutex<Last>);

#[derive(Default)]
struct Last {
    /// Asked for by a person or a change: told even when it is the same.
    expected: HashSet<Check>,
    loaded: Option<Box<Loaded>>,
    tailnet: Option<Result<Vec<tailnet::Device>, String>>,
    probed: Option<Probed>,
    doctor: Option<Result<ops::Doctor, String>>,
    settings: Option<Result<ops::HostSettings, String>>,
}

impl Told {
    fn expect(&self, what: &[Check]) {
        self.0.locked().expected.extend(what);
    }

    /// Hands `event` to the app, unless it says nothing new. Whether the
    /// app has something to look at. Under one lock, so what is remembered
    /// last is what the app hears last.
    pub fn tell(&self, events: &mpsc::Sender<Event>, event: Event) -> bool {
        let mut last = self.0.locked();
        let last = &mut *last;
        let (what, same) = match &event {
            Event::Loaded(now) => (
                Check::Load,
                last.loaded.as_ref().is_some_and(|was| now.reads_as(was)),
            ),
            Event::Tailnet(now) => (Check::Tailnet, last.tailnet.as_ref() == Some(now)),
            Event::Probed(now) => (
                Check::Probe,
                last.probed
                    .as_ref()
                    .is_some_and(|was| probed_alike(now, was)),
            ),
            Event::Doctor(now) => (Check::Doctor, last.doctor.as_ref() == Some(now)),
            Event::HostSettings(now) => (Check::HostSettings, last.settings.as_ref() == Some(now)),
            _ => return events.send(event).is_ok(),
        };
        if same && !last.expected.remove(&what) {
            return false;
        }
        last.expected.remove(&what);
        match &event {
            Event::Loaded(now) => last.loaded = Some(now.clone()),
            Event::Tailnet(now) => last.tailnet = Some(now.clone()),
            Event::Probed(now) => last.probed = Some(now.clone()),
            Event::Doctor(now) => last.doctor = Some(now.clone()),
            Event::HostSettings(now) => last.settings = Some(now.clone()),
            _ => {}
        }
        events.send(event).is_ok()
    }
}
