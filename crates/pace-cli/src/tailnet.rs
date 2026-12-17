//! Which Tailscale this device uses, and the one built into Pace Remote:
//! how it stands, signing it in and out, and the choice between the two.
//! Shared by the `pace tailnet` command and the apps' Settings.
//!
//! The Tailscale app, where it is installed and connected, stays the
//! default and is never touched from here. The built-in one is a tailnet
//! device of its own that lives inside Pace Remote and carries only its
//! traffic (`pace_network::node`).

use crate::Paths;
use anyhow::Context;
use pace_network::{
    reach::Way,
    tailnet::{Settings, Use},
    tailscale::{LocalApi, TailnetStatus},
};
use std::time::Duration;

/// One Tailscale's side of [`Standing`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Side {
    /// It is there to use: the app is installed, or the built-in node's
    /// program is.
    pub present: bool,
    /// Signed in and connected.
    pub connected: bool,
    /// Its own word for its state (`Running`, `NeedsLogin`, `Stopped`),
    /// when it was asked.
    pub state: String,
    /// This device's name and address on the tailnet, when connected.
    pub name: String,
    /// This device's address on the tailnet, when connected.
    pub address: String,
    /// Who it is signed in as.
    pub login: String,
    /// When this device's key expires, as Unix seconds; `None` when key
    /// expiry is off (or it is not connected).
    pub key_expires: Option<u64>,
}

impl Side {
    fn of(status: &TailnetStatus) -> Self {
        Self {
            present: true,
            connected: status.running,
            state: status.state.clone(),
            name: status.me.name.clone(),
            address: status
                .me
                .addresses
                .iter()
                .find(|a| a.is_ipv4())
                .or(status.me.addresses.first())
                .map(ToString::to_string)
                .unwrap_or_default(),
            login: status.me.login.clone().unwrap_or_default(),
            key_expires: status.me.key_expires,
        }
    }
}

/// How this device's Tailscale stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// Which Tailscale the person chose.
    pub choice: Use,
    /// The control server the built-in one signs in to, when not
    /// Tailscale's own.
    pub control_url: Option<String>,
    /// The one in use now, if either is connected.
    pub in_use: Option<Way>,
    /// The Tailscale app's side.
    pub app: Side,
    /// The built-in node's side.
    pub built_in: Side,
    /// The built-in one was signed in before (it has an identity).
    pub signed_in: bool,
    /// This computer's system service holds the built-in one, so it is on
    /// the tailnet before anyone signs in; this program uses it through
    /// that service.
    pub by_service: bool,
    /// The page where its person signs it in, while it waits for that.
    pub sign_in_url: Option<String>,
}

const ASK: Duration = Duration::from_secs(3);

async fn status_of(api: &LocalApi) -> Option<TailnetStatus> {
    tokio::time::timeout(ASK, api.status()).await.ok()?.ok()
}

/// How things stand. Starts nothing: a built-in node that is not running
/// is only looked at on disk.
pub async fn standing(paths: &Paths) -> Standing {
    let home = paths.tailnet_home();
    pace_network::tailnet::set_home(home.clone());
    let settings = Settings::load(&home);
    let chosen = pace_network::tailnet::choose().await;
    let mut out = Standing {
        choice: settings.choice,
        control_url: settings.control_url,
        signed_in: pace_network::node::signed_in_here(&home).await,
        by_service: pace_network::node::held_by_service(&home),
        ..Standing::default()
    };
    if let Some(api) = LocalApi::system() {
        out.app.present = true;
        if let Some(status) = status_of(&api).await {
            out.app = Side::of(&status);
        }
    }
    out.built_in.present = pace_network::node::reachable(&home);
    let mut chosen_way = chosen.as_ref().map(|c| c.way);
    if let Some(chosen) = &chosen
        && chosen.way == Way::BuiltIn
        && let Some(status) = status_of(&chosen.api).await
    {
        out.sign_in_url = status.auth_url.clone().filter(|_| !status.running);
        out.built_in = Side::of(&status);
    } else if out.built_in.present
        && let Some(api) = pace_network::tailnet::running_built_in_api(&home).await
        && let Some(status) = status_of(&api).await
    {
        // Under Use::Auto while signing in (before the profile is written to
        // tailscaled.state), choose() returns None; still query the running
        // built-in node so sign_in_url and live connection status show up.
        out.sign_in_url = status.auth_url.clone().filter(|_| !status.running);
        out.built_in = Side::of(&status);
        if status.running {
            out.signed_in = true;
            if settings.choice != Use::App && !out.app.connected {
                let refreshed = pace_network::tailnet::choose().await;
                chosen_way = refreshed.map(|c| c.way);
            }
        }
    }
    out.in_use = chosen_way.filter(|way| match way {
        Way::BuiltIn => out.built_in.connected,
        _ => out.app.connected,
    });
    out
}

/// What signing in came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// Connected: this device's name and address on the tailnet.
    Connected {
        /// This device's name on the tailnet.
        name: String,
        /// Its address there.
        address: String,
    },
    /// Its person signs it in on this page. Nothing here opens it.
    Page(String),
}

/// Longest signing in may take before it says why it stopped: starting
/// the node, and its first word from the control server. With a key it
/// connects or the key was not taken; without one it gives a page.
const SIGN_IN_WITHIN: Duration = Duration::from_secs(30);
const SIGN_IN_WITH_KEY_WITHIN: Duration = Duration::from_secs(60);

/// Starts the built-in Tailscale and signs it in: with the identity it
/// has, with `auth_key` (a key made in the tailnet's admin console, for a
/// computer with nobody at it), or as far as the page its person signs in
/// on. The Tailscale app is left as it is. Gives up with what went wrong
/// within [`SIGN_IN_WITHIN`] (a minute with a key), whatever the node or
/// the network does.
pub async fn sign_in(paths: &Paths, auth_key: Option<&str>) -> anyhow::Result<SignIn> {
    anyhow::ensure!(
        pace_network::node::reachable(&paths.tailnet_home()),
        "the built-in Tailscale ({}) is not installed beside this program. Install Pace \
         Remote again, or use the Tailscale app",
        pace_network::node::PROGRAM
    );
    let home = paths.tailnet_home();
    pace_network::tailnet::set_home(home.clone());
    let within = if auth_key.is_some() {
        SIGN_IN_WITH_KEY_WITHIN
    } else {
        SIGN_IN_WITHIN
    };
    let until = tokio::time::Instant::now() + within;
    // What the node last said, for the error when it says nothing more.
    let mut last: Option<TailnetStatus> = None;
    let signing = sign_in_until(auth_key, &mut last);
    match tokio::time::timeout_at(until, signing).await {
        Ok(done) => done,
        Err(_) => Err(not_connected(&home, auth_key.is_some(), last.as_ref())),
    }
}

/// [`sign_in`] without its bound, which ends it; `last` keeps the node's
/// latest word.
async fn sign_in_until(
    auth_key: Option<&str>,
    last: &mut Option<TailnetStatus>,
) -> anyhow::Result<SignIn> {
    let node = pace_network::tailnet::node_up(auth_key)
        .await
        .context("can't start the built-in Tailscale")?;
    let api = node
        .api()
        .context("the built-in Tailscale started and gave no way to ask it")?;
    let asked_after = tokio::time::Instant::now() + Duration::from_secs(2);
    let mut asked = false;
    loop {
        if let Some(status) = status_of(&api).await {
            if status.running {
                return Ok(SignIn::Connected {
                    name: status.me.name.clone(),
                    address: Side::of(&status).address,
                });
            }
            if let Some(url) = status.auth_url.clone()
                && auth_key.is_none()
            {
                return Ok(SignIn::Page(url));
            }
            // A node that was signed out waits to be asked for a page.
            if status.state == "NeedsLogin"
                && auth_key.is_none()
                && !asked
                && tokio::time::Instant::now() >= asked_after
            {
                asked = true;
                node.sign_in()
                    .await
                    .context("can't ask for a sign-in page")?;
            }
            *last = Some(status);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Why signing in came to nothing, as far as the node says.
fn not_connected(
    home: &std::path::Path,
    with_key: bool,
    last: Option<&TailnetStatus>,
) -> anyhow::Error {
    let server = Settings::load(home)
        .control_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| "Tailscale's service".to_owned());
    // The node's own words: why it isn't connected, when it says. Its
    // guess that Screen Time blocks it comes with any refused connection
    // on an Apple system, and names a setting a phone app has nothing to
    // do with.
    let said = last
        .map(|s| {
            s.health
                .iter()
                .map(|h| h.trim().trim_end_matches('.'))
                .filter(|h| !h.is_empty() && !h.contains("Screen Time"))
        })
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
    let said = if said.is_empty() {
        String::new()
    } else {
        format!(" It says: {said}.")
    };
    if with_key {
        return anyhow::anyhow!(
            "the built-in Tailscale didn't connect with that key.{said} Check that the key is \
             still valid, and that this device can reach {server}"
        );
    }
    if pace_network::node::signed_in(home) {
        // Its identity is kept: there is no page to give until the
        // control server answers, which says whether it is still valid.
        anyhow::anyhow!(
            "the built-in Tailscale is signed in, but couldn't reach {server}.{said} Check this \
             device's internet connection and try again"
        )
    } else {
        anyhow::anyhow!(
            "the built-in Tailscale didn't get a sign-in page from {server}.{said} Check this \
             device's internet connection and try again"
        )
    }
}

/// Waits for the person to finish on the sign-in page: `Some` with this
/// device's name and address once it is connected, `None` when `within`
/// passed first.
pub async fn signed_in(within: Duration) -> Option<(String, String)> {
    let api = pace_network::tailnet::node().await.ok()?.api()?;
    let until = tokio::time::Instant::now() + within;
    while tokio::time::Instant::now() < until {
        if let Some(status) = status_of(&api).await
            && status.running
        {
            pace_network::tailnet::choose().await;
            return Some((status.me.name.clone(), Side::of(&status).address));
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    None
}

/// Signs the built-in Tailscale out. It keeps its identity, so signing in
/// again is the same device.
pub async fn sign_out(paths: &Paths) -> anyhow::Result<()> {
    pace_network::tailnet::set_home(paths.tailnet_home());
    let node = pace_network::tailnet::node().await?;
    if node.standing().await?.up {
        node.sign_out().await?;
        node.down().await?;
    }
    pace_network::tailnet::choose().await;
    Ok(())
}

/// Stops the built-in Tailscale and deletes its identity: the next
/// sign-in is a new device on the tailnet. For one whose key the tailnet
/// revoked. The old device stays listed in the tailnet's admin console
/// until it is removed there.
pub async fn forget(paths: &Paths) -> anyhow::Result<()> {
    pace_network::tailnet::set_home(paths.tailnet_home());
    pace_network::tailnet::node().await?.forget().await?;
    pace_network::tailnet::choose().await;
    Ok(())
}

/// Chooses which Tailscale this device uses.
pub async fn set_use(paths: &Paths, choice: Use) -> anyhow::Result<()> {
    let home = paths.tailnet_home();
    let mut settings = Settings::load(&home);
    settings.choice = choice;
    settings.save(&home)?;
    pace_network::tailnet::choose().await;
    Ok(())
}

/// Names the control server the built-in Tailscale signs in to: a
/// self-hosted one (headscale), or `None` for Tailscale's own. A node
/// that is signed in keeps its tailnet until it is signed out.
pub fn set_control(paths: &Paths, url: Option<&str>) -> anyhow::Result<()> {
    let url = url.map(str::trim).filter(|u| !u.is_empty());
    if let Some(url) = url {
        anyhow::ensure!(
            url.starts_with("https://") || url.starts_with("http://"),
            "{url:?} isn't a control server's address: it begins with https://"
        );
    }
    let home = paths.tailnet_home();
    let mut settings = Settings::load(&home);
    settings.control_url = url.map(str::to_owned);
    settings.save(&home)?;
    Ok(())
}
