//! Who is connected to this computer now: the screen session and every
//! SSH login, by the device's name in the fleet, for the connected sign
//! ([`crate::sign`]) and its Disconnect.
//!
//! Nothing here is on the frame path: a session takes a line on the list
//! as it starts and gives it up as it ends, and one thread of its own
//! tells the sign when the list changed.
//!
//! Guests are on the sign too (`crate::guests` words their lines): each
//! one that has the screen open, always with "Guest" before the name it
//! gave itself, and each device asking to be let in, which the sign shows
//! even while nobody is connected.
//!
//! Where the logins come from depends on who serves SSH. A host serves it
//! itself and reads `pace_ssh::gate`; a system service's SSH is served by
//! a helper running as the person, which sends its list here
//! ([`set_logins`]) and is asked to end one ([`end_login`]).

use crate::sign::{Person, Pump, Said, What};
use pace_network::{Conn, Fingerprint, fleet::FleetDir};
use pace_ssh::gate::OpenLogin;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

/// How long an agent's mark stays on the screen after its session ends:
/// an agent using the `pace` command opens a session for each step, and
/// its mark stays put between them.
const AGENT_LINGER: Duration = Duration::from_secs(4);

/// How long the person's Stop keeps a device's agents away: long enough
/// that one which simply tries again is turned away, short enough that
/// asking it again later works.
const AGENTS_STOPPED_FOR: Duration = Duration::from_secs(120);

/// How long someone who left stays on the sign. A viewer reconnecting, or
/// a program running one short `ssh` command after another, then does not
/// make the icon blink. What the person ended from the sign goes at once.
const LINGER: Duration = Duration::from_secs(2);

/// As many logins as a helper's list is read for: the SSH server holds
/// each device to far fewer.
const MOST_LOGINS: usize = 2048;

/// The id that means everyone on the sign.
pub const EVERYONE: &str = pace_sign::EVERYONE;

#[derive(Default)]
struct State {
    screens: HashMap<u64, (Fingerprint, Conn)>,
    logins: Vec<OpenLogin>,
    next: u64,
    changed: bool,
    /// What the person ended from the sign just now: when it leaves the
    /// list it does not linger.
    ended: HashMap<String, Instant>,
    /// The agents' sessions among `screens`, by its number there.
    agents: HashMap<u64, Agent>,
    /// Devices whose agents the person stopped, until when.
    stopped: HashMap<Fingerprint, Instant>,
}

/// An agent's session on the sign, and its mark.
struct Agent {
    mark: crate::sign::AgentMark,
}

struct Connected {
    state: Mutex<State>,
    wake: Condvar,
    fleet: FleetDir,
}

static CONNECTED: OnceLock<Arc<Connected>> = OnceLock::new();

/// Starts keeping the list and showing the sign, for as long as the host
/// runs. Called once, inside the host's runtime.
pub fn start(fleet: FleetDir) {
    let me = Arc::new(Connected {
        state: Mutex::default(),
        wake: Condvar::new(),
        fleet,
    });
    if CONNECTED.set(me.clone()).is_err() {
        return;
    }
    if !serves_ssh_elsewhere() {
        let mut logins = pace_ssh::gate::watch_logins();
        tokio::spawn(async move {
            loop {
                let now = logins.borrow_and_update().clone();
                set_logins(now);
                if logins.changed().await.is_err() {
                    return;
                }
            }
        });
    }
    let started = std::thread::Builder::new()
        .name("connected-sign".into())
        .spawn(move || publish(&me, &out()));
    if let Err(e) = started {
        tracing::warn!("cannot start the connected sign: {e}");
    }
}

/// Whether a helper, not this process, serves SSH.
fn serves_ssh_elsewhere() -> bool {
    #[cfg(windows)]
    let elsewhere = crate::windows::remote::in_service();
    #[cfg(unix)]
    let elsewhere = crate::system::in_service();
    elsewhere
}

/// Where the sign is drawn.
enum Out {
    /// By a process this one starts, in this person's session.
    Pump(Pump),
    /// By the owner's helper, which the system service tells.
    #[cfg(unix)]
    Helper,
}

impl Out {
    fn show(&self, people: Vec<Person>) {
        match self {
            Self::Pump(pump) => pump.show(people),
            #[cfg(unix)]
            Self::Helper => crate::system::remote::show_sign(people),
        }
    }
}

fn out() -> Out {
    #[cfg(unix)]
    if crate::system::in_service() {
        return Out::Helper;
    }
    #[cfg(windows)]
    let spawn = if crate::windows::remote::in_service() {
        crate::windows::remote_ssh::sign_in_console()
    } else {
        crate::sign::own_session(Vec::new)
    };
    #[cfg(not(windows))]
    let spawn = crate::sign::own_session(Vec::new);
    Out::Pump(Pump::start(spawn, Box::new(heard)))
}

/// What the sign's process said.
fn heard(said: Said) {
    match said {
        Said::End(id) => end(&id),
        Said::Surface(surface) => crate::sign::note_surface(&surface),
        Said::Chips(chips) => set_chips(chips),
    }
}

/// Tells the sign whenever the list changes.
fn publish(me: &Connected, out: &Out) {
    let mut shown: Vec<Person> = Vec::new();
    let mut leaving: Vec<(Person, Instant)> = Vec::new();
    loop {
        let here = me.people();
        let ended_now = |state: &mut State, id: &str| {
            let now = Instant::now();
            state.ended.retain(|_, until| *until > now);
            state.ended.contains_key(id)
                || state.ended.contains_key(EVERYONE)
                || state
                    .ended
                    .keys()
                    .any(|k| k.starts_with(AGENT_PREFIX) && id.starts_with(&format!("{k}:")))
        };
        {
            let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
            for person in &shown {
                if !here.iter().any(|p| p.id == person.id)
                    && !leaving.iter().any(|(p, _)| p.id == person.id)
                    && !ended_now(&mut state, &person.id)
                {
                    let linger = if person.agent.is_some() {
                        AGENT_LINGER
                    } else {
                        LINGER
                    };
                    leaving.push((person.clone(), Instant::now() + linger));
                }
            }
            leaving.retain(|(person, until)| {
                *until > Instant::now()
                    && !here.iter().any(|p| p.id == person.id)
                    && !ended_now(&mut state, &person.id)
            });
        }
        let mut next = here;
        next.extend(leaving.iter().map(|(person, _)| person.clone()));
        next.sort_by(|a, b| (&a.name, a.what, &a.id).cmp(&(&b.name, b.what, &b.id)));
        if next != shown {
            tracing::debug!(
                "the connected sign lists: {}",
                if next.is_empty() {
                    "nobody".to_owned()
                } else {
                    next.iter()
                        .map(|p| format!("{} ({})", p.name, p.what.word()))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            );
            out.show(next.clone());
            shown = next;
        }
        let soonest = leaving.iter().map(|(_, until)| *until).min();
        let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
        while !state.changed {
            let wait = soonest.map_or(Duration::from_secs(3600), |at| {
                at.saturating_duration_since(Instant::now())
            });
            if wait.is_zero() {
                break;
            }
            let (back, timed) = me
                .wake
                .wait_timeout(state, wait)
                .unwrap_or_else(|e| e.into_inner());
            state = back;
            if timed.timed_out() && soonest.is_some() {
                break;
            }
        }
        state.changed = false;
    }
}

impl Connected {
    fn changed(&self, state: &mut State) {
        state.changed = true;
        self.wake.notify_all();
    }

    /// Everyone on the list, one line per device and kind of use.
    fn people(&self) -> Vec<Person> {
        let mut counts: BTreeMap<(String, What), u32> = BTreeMap::new();
        let mut agents: Vec<Person> = Vec::new();
        {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for (id, (key, _)) in &state.screens {
                // An agent's session is a line of its own, with its mark.
                if let Some(agent) = state.agents.get(id) {
                    agents.push(Person {
                        id: agent_id(key, *id),
                        name: agent.mark.device.clone(),
                        what: What::Screen,
                        count: 1,
                        guest: None,
                        note: String::new(),
                        lasting: false,
                        agent: Some(agent.mark.clone()),
                    });
                    continue;
                }
                *counts.entry((key.to_string(), What::Screen)).or_default() += 1;
            }
            for login in &state.logins {
                if login.terminal {
                    *counts
                        .entry((login.key.clone(), What::Terminal))
                        .or_default() += 1;
                }
                if login.files {
                    *counts.entry((login.key.clone(), What::Files)).or_default() += 1;
                }
            }
        }
        // Guests: who is here, and who is asking to be.
        let guests: Vec<Person> = crate::guests::get()
            .map(|guests| guests.lines())
            .unwrap_or_default()
            .into_iter()
            .map(|(id, line)| Person {
                id,
                name: line.label.clone(),
                what: What::Screen,
                count: 1,
                guest: Some(line),
                note: String::new(),
                lasting: false,
                agent: None,
            })
            .collect();
        let guests: Vec<Person> = guests.into_iter().chain(agents).collect();
        if counts.is_empty() {
            return guests;
        }
        // Read off the lock: the roster is a file.
        let fleet = self.fleet.load().ok().flatten();
        let name_of = |key: &str| -> String {
            let name = key
                .parse::<Fingerprint>()
                .ok()
                .and_then(|fp| {
                    let fleet = fleet.as_ref()?;
                    fleet.roster.member_with(&fp).map(|m| m.shown().to_owned())
                })
                .unwrap_or_default();
            let name = pace_protocol::text::shown_within(&name, 48).into_owned();
            if name.is_empty() {
                "Unnamed Device".to_owned()
            } else {
                name
            }
        };
        let doing = doing().clone();
        counts
            .into_iter()
            .map(|((key, what), count)| {
                let name = name_of(&key);
                let by = |who: Option<Fingerprint>| {
                    what == What::Screen && who.is_some_and(|who| who.to_string() == key)
                };
                // Each picture's: a device's second screen is its own.
                let how = doing.iter().find_map(|(_, (added, _))| {
                    added.filter(|(who, _)| by(Some(*who))).map(|(_, how)| how)
                });
                let blanked = doing.iter().any(|(_, (_, blanked))| by(*blanked));
                Person {
                    id: format!("{key}:{}", what.word()),
                    lasting: matches!(how, Some(pace_sign::Added::Main { .. })),
                    note: pace_sign::screens_note(&name, how, blanked),
                    name,
                    what,
                    count,
                    guest: None,
                    agent: None,
                }
            })
            .chain(guests)
            .collect()
    }
}

/// Which device added a screen to this computer, and which blanked its
/// monitors, for the sign to tell whoever is at it: each picture's, by its
/// number (a second screen has a picture of its own).
static DOING: Mutex<Vec<(u64, Doing)>> = Mutex::new(Vec::new());

type Doing = (Option<(Fingerprint, pace_sign::Added)>, Option<Fingerprint>);

fn doing() -> std::sync::MutexGuard<'static, Vec<(u64, Doing)>> {
    DOING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Picture `picture`'s screens as they are now: who added one, who
/// blanked them.
pub fn screens_doing(
    picture: u64,
    added: Option<(Fingerprint, pace_sign::Added)>,
    blanked: Option<Fingerprint>,
) {
    {
        let mut list = doing();
        let now = (added, blanked);
        let at = list.iter().position(|(key, _)| *key == picture);
        if at.map(|at| &list[at].1) == Some(&now) || (at.is_none() && now == (None, None)) {
            return;
        }
        list.retain(|(key, _)| *key != picture);
        if now != (None, None) {
            list.push((picture, now));
        }
    }
    changed();
}

/// Something the sign shows changed that is not kept here: a guest's
/// line (`crate::guests`).
pub fn changed() {
    if let Some(me) = CONNECTED.get() {
        let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
        me.changed(&mut state);
    }
}

/// A screen session's line on the list, for as long as it is held.
pub struct OnSign(Option<u64>);

/// The session on `conn`, from `key`, is on the screen.
pub fn screen(key: Fingerprint, conn: Conn) -> OnSign {
    let Some(me) = CONNECTED.get() else {
        return OnSign(None);
    };
    let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
    state.next += 1;
    let id = state.next;
    state.screens.insert(id, (key, conn));
    me.changed(&mut state);
    OnSign(Some(id))
}

impl Drop for OnSign {
    fn drop(&mut self) {
        if let (Some(id), Some(me)) = (self.0, CONNECTED.get()) {
            let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
            state.screens.remove(&id);
            state.agents.remove(&id);
            me.changed(&mut state);
        }
    }
}

/// Where the agents' chips are, in the desktop's pixels, as the sign said.
static CHIPS: Mutex<Vec<[i32; 4]>> = Mutex::new(Vec::new());

/// The sign's word for where the agents' chips are: only so many, each of
/// a sane size.
pub fn set_chips(mut chips: Vec<[i32; 4]>) {
    chips.truncate(16);
    chips.retain(|c| c[2] > 0 && c[3] > 0 && c[2] < 4096 && c[3] < 1024);
    *CHIPS.lock().unwrap_or_else(|e| e.into_inner()) = chips;
}

/// Whether the desktop pixel `(x, y)` is on an agent's chip, or near it:
/// an agent's click there is held back while the chip moves away, since
/// the agent cannot see the chip it would press.
pub fn on_chip(x: i32, y: i32) -> bool {
    const NEAR: i32 = 24;
    CHIPS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|c| {
            x >= c[0] - NEAR && y >= c[1] - NEAR && x < c[0] + c[2] + NEAR && y < c[1] + c[3] + NEAR
        })
}

/// What an agent's line on the sign is called: the device's key and the
/// session's number, so a Stop can end every agent of that device.
const AGENT_PREFIX: &str = "agent:";

fn agent_id(key: &Fingerprint, id: u64) -> String {
    format!("{AGENT_PREFIX}{key}:{id}")
}

/// How much longer the person's Stop keeps agents of the device `key`
/// away, if it does.
pub fn agents_stopped(key: &Fingerprint) -> Option<Duration> {
    let me = CONNECTED.get()?;
    let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    state.stopped.retain(|_, until| *until > now);
    state.stopped.get(key).map(|until| *until - now)
}

/// The session on the sign as `on` is an AI agent's: its line says so,
/// and its mark shows on the screen from now on, as `mark` has it.
pub fn agent(on: &OnSign, mark: crate::sign::AgentMark) {
    let (Some(id), Some(me)) = (on.0, CONNECTED.get()) else {
        return;
    };
    let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
    if !state.screens.contains_key(&id) {
        return;
    }
    let same = state.agents.get(&id).is_some_and(|a| a.mark == mark);
    #[cfg(target_os = "macos")]
    if !state.agents.contains_key(&id) {
        crate::macos::capture::exclude_marks();
    }
    if !same {
        state.agents.insert(id, Agent { mark });
        me.changed(&mut state);
    }
}

/// Ends every agent session of the device `key`, and keeps its agents
/// away for a while: the person at the computer chose Stop.
fn stop_agents(me: &Connected, key: Fingerprint) {
    let conns: Vec<Conn> = {
        let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
        let until = Instant::now() + AGENTS_STOPPED_FOR;
        state.stopped.insert(key, until);
        state.ended.insert(
            format!("{AGENT_PREFIX}{key}"),
            Instant::now() + 2 * AGENT_LINGER,
        );
        let conns = state
            .agents
            .keys()
            .filter_map(|id| state.screens.get(id))
            .filter(|(k, _)| *k == key)
            .map(|(_, conn)| conn.clone())
            .collect();
        me.changed(&mut state);
        conns
    };
    tracing::info!("the person at this computer stopped the agents of device {key}");
    let left = AGENTS_STOPPED_FOR.as_secs().to_string();
    for conn in conns {
        conn.close(
            pace_protocol::control::CLOSE_AGENT_STOPPED.into(),
            left.as_bytes(),
        );
    }
}

/// The SSH logins open now. A helper's word: only well-formed keys are
/// taken, and only so many.
pub fn set_logins(mut logins: Vec<OpenLogin>) {
    let Some(me) = CONNECTED.get() else {
        return;
    };
    logins.truncate(MOST_LOGINS);
    logins.retain(|login| login.key.parse::<Fingerprint>().is_ok());
    let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
    if state.logins != logins {
        state.logins = logins;
        me.changed(&mut state);
    }
}

/// The person chose Disconnect for one line of the sign, or for
/// [`EVERYONE`]. What it names has already gone when nothing matches.
pub fn end(id: &str) {
    let Some(me) = CONNECTED.get() else {
        return;
    };
    // An agent's Stop, from its chip or the sign's menu: every agent of
    // that device, even one that already left (the `pace` command's).
    if let Some(rest) = id.strip_prefix(AGENT_PREFIX) {
        if let Some(key) = rest
            .rsplit_once(':')
            .and_then(|(k, _)| k.parse::<Fingerprint>().ok())
        {
            stop_agents(me, key);
        }
        return;
    }
    // A guest's line has choices of its own; and Disconnect Everyone
    // means guests too, with their invites.
    if let Some(guests) = crate::guests::get() {
        if id.starts_with("guest:") {
            guests.chosen(id);
            return;
        }
        if id == EVERYONE {
            guests.end_all(&crate::guests::By::here());
        }
    }
    if id == EVERYONE {
        let keys: Vec<Fingerprint> = {
            let state = me.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut keys: Vec<Fingerprint> = state
                .agents
                .keys()
                .filter_map(|n| state.screens.get(n).map(|(key, _)| *key))
                .collect();
            keys.dedup();
            keys
        };
        for key in keys {
            stop_agents(me, key);
        }
    }
    let wanted = id.rsplit_once(':');
    let is = |key: &str, what: What| {
        id == EVERYONE || wanted.is_some_and(|(k, w)| k == key && w == what.word())
    };
    let (screens, logins) = {
        let mut state = me.state.lock().unwrap_or_else(|e| e.into_inner());
        let screens: Vec<Conn> = state
            .screens
            .iter()
            .filter(|(n, _)| !state.agents.contains_key(n))
            .map(|(_, held)| held)
            .filter(|(key, _)| is(&key.to_string(), What::Screen))
            .map(|(_, conn)| conn.clone())
            .collect();
        let logins: Vec<u64> = state
            .logins
            .iter()
            .filter(|login| {
                (login.terminal && is(&login.key, What::Terminal))
                    || (login.files && is(&login.key, What::Files))
            })
            .map(|login| login.id)
            .collect();
        // Only what is really there is remembered: the id is the sign's
        // word, and a name that matches nothing leaves no trace.
        if screens.is_empty() && logins.is_empty() {
            return;
        }
        state
            .ended
            .insert(id.to_owned(), Instant::now() + 2 * LINGER);
        me.changed(&mut state);
        (screens, logins)
    };
    tracing::info!("the person at this computer chose Disconnect");
    for conn in screens {
        conn.close(pace_protocol::control::CLOSE_DISCONNECTED.into(), b"");
    }
    for login in logins {
        end_login(login);
    }
}

/// Ends one login, wherever SSH is served.
fn end_login(id: u64) {
    #[cfg(unix)]
    if crate::system::in_service() {
        crate::system::remote::end_login(id);
        return;
    }
    #[cfg(windows)]
    if crate::windows::remote::in_service() {
        crate::windows::remote_ssh::end_login(id);
        return;
    }
    pace_ssh::gate::end_login(id);
}
