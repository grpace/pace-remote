//! Which Tailscale this machine uses for Pace Remote: the Tailscale app,
//! or the node built into Pace Remote (`crate::node`).
//!
//! The Tailscale app stays the default: where it is installed and
//! connected, it is used, and the built-in node is never started. The
//! built-in node is the fallback for a machine without the app, once its
//! person has signed it in, and a choice in Settings. Neither is needed:
//! a fleet also works on a local network, or over a port its owner opened
//! to the internet (`crate::reach`).
//!
//! The choice is kept in the tailnet folder, beside the fleet's, so the
//! host, the app and the `pace` command of one data folder agree. A
//! program names that folder once ([`set_home`]) and asks again whenever
//! it matters ([`choose`]); what it got is then what
//! [`crate::tailscale::here`] asks.

use crate::{node::Node, reach::Way, tailscale::LocalApi};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::Duration,
};

/// The settings file in the tailnet folder.
const FILE: &str = "settings.json";

/// Which Tailscale a person chose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Use {
    /// The Tailscale app when it is connected, else the built-in node
    /// when it was signed in.
    #[default]
    Auto,
    /// The Tailscale app only.
    App,
    /// The node built into Pace Remote, whether or not the app is there.
    BuiltIn,
}

impl Use {
    /// Its name in the settings file.
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::App => "app",
            Self::BuiltIn => "built-in",
        }
    }

    /// The choice named `id` in the settings file.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "auto" => Some(Self::Auto),
            "app" => Some(Self::App),
            "built-in" => Some(Self::BuiltIn),
            _ => None,
        }
    }
}

/// What the tailnet folder's settings file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, rename = "use")]
    pub choice: Use,
    /// A control server other than Tailscale's own, for the built-in
    /// node: a self-hosted one (headscale).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_url: Option<String>,
    /// The built-in node's name on the tailnet, when not this machine's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hostname: Option<String>,
}

impl Settings {
    /// The settings in `home`, or the defaults.
    pub fn load(home: &Path) -> Self {
        std::fs::read(home.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Writes the settings to `home`.
    pub fn save(&self, home: &Path) -> io::Result<()> {
        std::fs::create_dir_all(home)?;
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        std::fs::write(home.join(FILE), text)
    }
}

/// The tailnet a system service is on, as it tells the helper that serves
/// SSH as its owner. That helper reads no choice of its own: the owner's
/// folder may say something else, and a Tailscale app may be connected to
/// another tailnet altogether.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ServiceWay {
    /// The node the service holds, through its door.
    BuiltIn,
    /// The Tailscale app.
    App,
    /// No tailnet: the local network or an open port, if those are on.
    Neither,
}

/// What a helper is told about the service's tailnet with each plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Following {
    pub way: ServiceWay,
    /// The service is on it now, so SSH belongs there too.
    pub connected: bool,
}

/// The Tailscale in use here.
#[derive(Debug, Clone)]
pub struct Chosen {
    /// [`Way::Tailscale`] or [`Way::BuiltIn`].
    pub way: Way,
    pub api: LocalApi,
    /// The built-in node, when that is the one in use: its sockets are
    /// the node's, not the system's.
    pub node: Option<Arc<Node>>,
    /// This device on the tailnet, as it stood when this was decided,
    /// while it is connected.
    pub me: Option<crate::tailscale::TailnetNode>,
}

struct State {
    home: Option<PathBuf>,
    /// The device's name for the node, when the system's host name is
    /// not one (a phone's is `localhost`).
    name: Option<String>,
    chosen: Option<Chosen>,
    /// Whether [`choose`] ever ran: before it, the Tailscale app's
    /// daemon is what there is to ask.
    decided: bool,
    /// The node, kept for as long as the program runs once it was opened:
    /// its control connection is what holds the node up.
    node: Option<Arc<Node>>,
    /// The service's tailnet, in a helper that serves for it: this, and
    /// never the program's own settings, decides.
    following: Option<ServiceWay>,
}

static STATE: RwLock<State> = RwLock::new(State {
    home: None,
    name: None,
    chosen: None,
    decided: false,
    node: None,
    following: None,
});

fn state() -> std::sync::RwLockReadGuard<'static, State> {
    STATE.read().unwrap_or_else(|e| e.into_inner())
}

fn state_mut() -> std::sync::RwLockWriteGuard<'static, State> {
    STATE.write().unwrap_or_else(|e| e.into_inner())
}

/// The tailnet folder that goes with a fleet folder: `tailnet`, beside
/// it. Beside the Windows service's machine-wide fleet folder, where its
/// owner may not make folders, it is the one in their own data folder.
pub fn home_beside(fleet_dir: &Path) -> PathBuf {
    if let (Some(parent), Some(machine)) = (fleet_dir.parent(), crate::machine::dir())
        && parent == machine
        && let Ok(root) = crate::standin::data_root()
    {
        return root.join(crate::machine::TAILNET);
    }
    fleet_dir
        .parent()
        .map_or_else(|| PathBuf::from("tailnet"), |p| p.join("tailnet"))
}

/// Names this program's tailnet folder. Until this is called the program
/// knows only the Tailscale app.
pub fn set_home(home: PathBuf) {
    state_mut().home = Some(home);
}

/// The name the built-in node takes on the tailnet when its settings
/// give none: for a phone, whose own host name says nothing.
pub fn set_name(name: String) {
    state_mut().name = Some(name).filter(|n| !n.trim().is_empty());
}

/// This program's tailnet folder, if it named one.
pub fn home() -> Option<PathBuf> {
    state().home.clone()
}

/// Makes this program a helper that serves for a system service: from now
/// on it uses the tailnet the service names, and no other.
pub fn set_following(way: ServiceWay) {
    state_mut().following = Some(way);
}

/// Whether this program is such a helper.
pub fn follows_service() -> bool {
    state().following.is_some()
}

/// The tailnet this program, a system service, is on: what it tells its
/// helper. A service set to the built-in node names it even while the node
/// is down, so that the helper waits for it instead of looking elsewhere.
pub fn service_way() -> ServiceWay {
    let state = state();
    let choice = state
        .home
        .as_deref()
        .map(Settings::load)
        .unwrap_or_default()
        .choice;
    match (choice, state.chosen.as_ref()) {
        (Use::BuiltIn, _) => ServiceWay::BuiltIn,
        (Use::App, _) => ServiceWay::App,
        (Use::Auto, Some(c)) if c.way == Way::BuiltIn => ServiceWay::BuiltIn,
        (Use::Auto, Some(c)) if c.me.is_some() => ServiceWay::App,
        (Use::Auto, _) => ServiceWay::Neither,
    }
}

/// In a helper: takes the service's word for which tailnet to use, and says
/// why not when the service is on it and this program cannot reach it yet.
/// The caller tries again; nothing here falls back to another tailnet.
pub async fn follow(plan: Following) -> Result<(), String> {
    set_following(plan.way);
    let chosen = choose().await;
    let wanted = match plan.way {
        _ if !plan.connected => return Ok(()),
        ServiceWay::Neither => return Ok(()),
        ServiceWay::BuiltIn => Way::BuiltIn,
        ServiceWay::App => Way::Tailscale,
    };
    if chosen.is_some_and(|c| c.way == wanted && c.me.is_some()) {
        return Ok(());
    }
    Err(format!(
        "waiting for this computer's system service's Tailscale ({}), which doesn't answer here \
         yet. SSH uses no other tailnet, and tries again in a few seconds",
        wanted.label()
    ))
}

/// What a program uses, given its own setting and, in a helper, the
/// service's word. `None`: no tailnet at all.
fn effective(own: Use, following: Option<ServiceWay>) -> Option<Use> {
    match following {
        None => Some(own),
        Some(ServiceWay::BuiltIn) => Some(Use::BuiltIn),
        Some(ServiceWay::App) => Some(Use::App),
        Some(ServiceWay::Neither) => None,
    }
}

/// Which Tailscale is in use, once each has been asked. `app` is whether
/// the app is connected, where it is installed. A person's explicit choice
/// of the built-in node is never answered with the app, which may be on
/// another tailnet.
fn pick(choice: Use, app: Option<bool>, node_usable: bool) -> Option<Way> {
    match (choice, app, node_usable) {
        (Use::BuiltIn, _, true) => Some(Way::BuiltIn),
        (Use::BuiltIn, _, false) => None,
        (_, Some(true), _) => Some(Way::Tailscale),
        (Use::Auto, _, true) => Some(Way::BuiltIn),
        // The app, installed and not connected, is still the one to say so.
        (_, Some(false), _) => Some(Way::Tailscale),
        _ => None,
    }
}

/// The Tailscale to ask on this machine: what [`choose`] last decided, and
/// before it ever ran, the Tailscale app's daemon.
pub(crate) fn api() -> Option<LocalApi> {
    let state = state();
    if state.decided || state.following.is_some() {
        state.chosen.as_ref().map(|c| c.api.clone())
    } else {
        LocalApi::system()
    }
}

/// What [`choose`] last decided.
pub fn chosen() -> Option<Chosen> {
    state().chosen.clone()
}

/// The built-in node, when it is the Tailscale in use here.
pub fn built_in() -> Option<Arc<Node>> {
    state().chosen.as_ref().and_then(|c| c.node.clone())
}

/// The built-in node of this program's folder, started if need be,
/// whichever Tailscale is in use: for signing it in.
pub async fn node() -> io::Result<Arc<Node>> {
    let (home, held) = {
        let state = state();
        (state.home.clone(), state.node.clone())
    };
    if let Some(node) = held {
        // A node that stopped (it was updated, or someone ended it) is
        // found again.
        if node.standing().await.is_ok() {
            return Ok(node);
        }
        // Clear the dead cached handle so subsequent calls don't keep poking it.
        let mut s = state_mut();
        if s.node.as_ref().is_some_and(|n| Arc::ptr_eq(n, &node)) {
            s.node = None;
        }
    }
    let home = home.ok_or_else(|| io::Error::other("this program has no tailnet folder"))?;
    let node = Node::open(&home).await?;
    state_mut().node = Some(node.clone());
    Ok(node)
}

/// The LocalAPI of an already-running built-in node for `home`, if one is
/// currently up (for example while waiting on a sign-in page under
/// `Use::Auto`). Never starts a node or waits on retries.
pub async fn running_built_in_api(home: &Path) -> Option<LocalApi> {
    let held = state().node.clone();
    if let Some(node) = held {
        if let Ok(st) = node.standing().await {
            if st.up {
                return node.api();
            }
            return None;
        }
        let mut s = state_mut();
        if s.node.as_ref().is_some_and(|n| Arc::ptr_eq(n, &node)) {
            s.node = None;
        }
    }
    let node = Node::connect_existing(home).await?;
    let st = node.standing().await.ok()?;
    if !st.up {
        return None;
    }
    let api = node.api();
    state_mut().node = Some(node);
    api
}

/// The name the built-in node goes by on the tailnet.
pub fn node_name(settings: &Settings) -> String {
    settings
        .hostname
        .clone()
        .or_else(|| state().name.clone())
        .or_else(crate::hostname)
        .unwrap_or_else(|| "pace-remote".to_owned())
}

/// Brings the built-in node up with this folder's settings.
pub async fn node_up(auth_key: Option<&str>) -> io::Result<Arc<Node>> {
    let home = home().ok_or_else(|| io::Error::other("this program has no tailnet folder"))?;
    let settings = Settings::load(&home);
    let node = node().await?;
    node.up(
        &node_name(&settings),
        settings.control_url.as_deref(),
        auth_key,
    )
    .await?;
    Ok(node)
}

/// [`choose`], no more often than every few seconds: for a program that
/// asks at every lookup. `fleet_dir` names its tailnet folder when it has
/// named none ([`home_beside`]).
pub async fn choose_lately(fleet_dir: &Path) -> Option<Chosen> {
    static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    if home().is_none() {
        set_home(home_beside(fleet_dir));
    }
    let due = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let due = last.is_none_or(|at| at.elapsed() >= Duration::from_secs(5));
        if due {
            *last = Some(std::time::Instant::now());
        }
        due
    };
    if due { choose().await } else { chosen() }
}

/// How long the Tailscale app's daemon is given to say whether it is
/// connected.
const ASK: Duration = Duration::from_secs(3);

/// Whether this machine has a tailnet to be reached on: the Tailscale app
/// connected, or a built-in node its person signed in (which may be a
/// moment from being back). Only asks: unlike [`choose`], it starts nothing.
pub async fn in_use(home: &Path) -> bool {
    let settings = Settings::load(home);
    if settings.choice != Use::BuiltIn
        && let Some(api) = LocalApi::system()
        && let Ok(Ok(status)) = tokio::time::timeout(ASK, api.status()).await
        && status.running
    {
        return true;
    }
    settings.choice != Use::App
        && crate::node::reachable(home)
        && crate::node::signed_in_here(home).await
}

/// How long a built-in node that was signed in before is given to be back
/// on its tailnet after it starts.
const STARTS_WITHIN: Duration = Duration::from_secs(8);

/// Decides which Tailscale this machine uses now, and keeps the answer
/// for [`crate::tailscale::here`]. Cheap enough to ask every few seconds:
/// it reads the settings, asks the app's daemon for its state, and starts
/// the built-in node only when that is the one to use.
pub async fn choose() -> Option<Chosen> {
    let (home, following) = {
        let state = state();
        (state.home.clone(), state.following)
    };
    let settings = home.as_deref().map(Settings::load).unwrap_or_default();
    let Some(choice) = effective(settings.choice, following) else {
        let mut state = state_mut();
        state.decided = true;
        state.chosen = None;
        return None;
    };
    let app = LocalApi::system();
    let connected = |status: Option<crate::tailscale::TailnetStatus>| {
        status.filter(|s| s.running).map(|s| s.me)
    };
    let app_me = match (&app, choice) {
        (_, Use::BuiltIn) | (None, _) => None,
        (Some(api), _) => connected(
            tokio::time::timeout(ASK, api.status())
                .await
                .ok()
                .and_then(Result::ok),
        ),
    };
    let from_app = |api: LocalApi, me| Chosen {
        way: Way::Tailscale,
        api,
        node: None,
        me,
    };
    let chosen = if app_me.is_some() {
        app.map(|api| from_app(api, app_me))
    } else {
        let built_in = match (&home, choice) {
            (_, Use::App) | (None, _) => false,
            (Some(_), Use::BuiltIn) => true,
            // By itself only for a node its person signed in before.
            (Some(home), Use::Auto) => crate::node::signed_in_here(home).await,
        };
        // A system service keeps its node's control port open whether or
        // not it was ever signed in, so that its owner can sign it in
        // through the door. Held down, it contacts no control server.
        if crate::node::is_service()
            && !built_in
            && choice != Use::App
            && crate::node::available()
            && let Err(e) = node().await
        {
            say_problem(&e);
        }
        // A node this program just started takes a moment to be back on
        // its tailnet: waited for here, so that what asked for it (a
        // session about to open, a host about to listen) finds it there.
        let mut fresh = false;
        let can_reach = home.as_deref().is_some_and(|home| {
            crate::node::reachable(home) && (following.is_some() || crate::node::worth_asking(home))
        });
        let node = if built_in && can_reach {
            // Choosing the built-in node is not signing it in: one with no
            // identity stays down, and contacts no control server, until
            // someone asks for that (`pace tailnet sign-in`). One already
            // up is waiting on its sign-in page.
            let started = async {
                let node = node().await?;
                let standing = node.standing().await?;
                fresh = !standing.up && standing.signed_in;
                if standing.up || standing.signed_in {
                    node_up(None).await.map(Some)
                } else {
                    Ok(None)
                }
            };
            match started.await {
                Ok(node) => {
                    *PROBLEM.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    node
                }
                Err(e) => {
                    say_problem(&e);
                    None
                }
            }
        } else {
            None
        };
        let usable = node
            .as_ref()
            .and_then(|n| n.api().map(|api| (n.clone(), api)));
        match pick(choice, app.as_ref().map(|_| false), usable.is_some()) {
            Some(Way::BuiltIn) => {
                let (node, api) = usable.expect("picked only when usable");
                let ask = || async {
                    connected(
                        tokio::time::timeout(ASK, api.status())
                            .await
                            .ok()
                            .and_then(Result::ok),
                    )
                };
                let mut me = ask().await;
                let until = tokio::time::Instant::now() + STARTS_WITHIN;
                while fresh && me.is_none() && tokio::time::Instant::now() < until {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    me = ask().await;
                }
                Some(Chosen {
                    way: Way::BuiltIn,
                    api,
                    node: Some(node),
                    me,
                })
            }
            Some(_) => app.map(|api| from_app(api, None)),
            None => None,
        }
    };
    let mut state = state_mut();
    state.decided = true;
    state.chosen = chosen.clone();
    chosen
}

/// The last thing said about the built-in node not being available: a
/// program asks every few seconds, and its log says each new thing once.
static PROBLEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn say_problem(e: &io::Error) {
    let text = e.to_string();
    let mut said = PROBLEM.lock().unwrap_or_else(|e| e.into_inner());
    if said.as_deref() != Some(text.as_str()) {
        tracing::warn!("the built-in Tailscale is not available: {text}");
        *said = Some(text);
    }
}

/// Connects to a TCP port of a fleet's computer: through the built-in
/// node for a tailnet address where that is this machine's Tailscale (the
/// system has no route there), and directly anywhere else.
pub async fn tcp_connect(addr: std::net::SocketAddr) -> io::Result<tokio::net::TcpStream> {
    match built_in() {
        Some(node) if crate::reach::is_tailnet(addr.ip()) => node.dial(addr).await,
        _ => tokio::net::TcpStream::connect(addr).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A helper serving for a system service takes the service's tailnet
    /// and no other, whatever its own folder says and whichever Tailscale
    /// happens to be connected here. The Tailscale app may be on a
    /// different tailnet from the fleet's.
    #[test]
    fn a_helper_never_leaves_the_services_tailnet() {
        for own in [Use::Auto, Use::App, Use::BuiltIn] {
            assert_eq!(
                effective(own, Some(ServiceWay::BuiltIn)),
                Some(Use::BuiltIn)
            );
            assert_eq!(effective(own, Some(ServiceWay::App)), Some(Use::App));
            assert_eq!(effective(own, Some(ServiceWay::Neither)), None);
            assert_eq!(effective(own, None), Some(own));
        }
        // The built-in node chosen and down, the app connected: nothing,
        // not the app.
        for app in [None, Some(false), Some(true)] {
            assert_eq!(pick(Use::BuiltIn, app, false), None);
            assert_eq!(pick(Use::BuiltIn, app, true), Some(Way::BuiltIn));
        }
        assert_eq!(pick(Use::App, Some(true), false), Some(Way::Tailscale));
        assert_eq!(pick(Use::App, None, false), None);
        assert_eq!(pick(Use::Auto, Some(true), true), Some(Way::Tailscale));
        assert_eq!(pick(Use::Auto, Some(false), true), Some(Way::BuiltIn));
    }
}
