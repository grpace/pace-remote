//! Where the app learns which devices are on the tailnet and how to reach
//! them: the machine's own Tailscale, or, for screenshots and trying the
//! app on one machine, a file that stands in for it (`--demo-tailnet`).

use pace_cli::{Resolver, Target};
use pace_network::tailscale;
use serde::Deserialize;
use std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::Arc,
};

/// A device on the tailnet, as the app shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// The full name, such as `studio.example-tailnet.ts.net`.
    pub name: String,
    /// The first label: `studio`.
    pub short: String,
    pub me: bool,
    pub online: bool,
    pub addresses: Vec<IpAddr>,
    /// When its Tailscale key expires, as Unix seconds; `None` when key
    /// expiry is off.
    pub key_expires: Option<u64>,
    /// Its operating system, as Tailscale names it, when it says.
    pub os: Option<String>,
}

impl Device {
    /// Whether `host` (a name, with or without a port, or an address)
    /// names this device.
    pub fn matches(&self, host: &str) -> bool {
        let host = host_part(host);
        host.eq_ignore_ascii_case(&self.name)
            || host.eq_ignore_ascii_case(&self.short)
            || host
                .parse::<IpAddr>()
                .is_ok_and(|ip| self.addresses.contains(&ip))
    }
}

/// `studio` from `studio:47600`, `[fd7a::1]:47600` or `studio`.
pub fn host_part(address: &str) -> &str {
    let address = address.trim();
    if let Some(rest) = address.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => host,
        _ => address,
    }
}

#[derive(Deserialize)]
pub struct DemoFile {
    devices: Vec<DemoDevice>,
    /// Text to replace in what `pace-host doctor` reports, so a
    /// screenshot shows example names instead of the real machine's.
    #[serde(default)]
    replace: Vec<(String, String)>,
    /// The loopback port this device waits to join on, and offers the
    /// fleet's key on (the default when absent).
    join_port: Option<u16>,
    /// Tailscale's state to pretend, such as `NeedsLogin`, or `missing`
    /// for not installed: to see what the app says then.
    state: Option<String>,
}

#[derive(Deserialize, Clone)]
pub struct DemoDevice {
    name: String,
    address: IpAddr,
    /// The port its host listens on, when it is not the default.
    port: Option<u16>,
    #[serde(default)]
    me: bool,
    #[serde(default = "yes")]
    online: bool,
    key_expires_in_days: Option<i64>,
    /// As Tailscale names it: `linux`, `windows`, `macOS`, `iOS`,
    /// `android`.
    os: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone)]
pub enum Source {
    System,
    Demo(Arc<DemoFile>),
}

impl Source {
    pub fn demo(path: &Path) -> anyhow::Result<Self> {
        let file: DemoFile = serde_json::from_slice(&std::fs::read(path)?)?;
        Ok(Self::Demo(Arc::new(file)))
    }

    /// Every device on the tailnet, this one first. An error says why
    /// there is no list, in words for the person.
    pub async fn devices(&self) -> Result<Vec<Device>, String> {
        match self {
            Self::Demo(demo) => {
                match demo.state.as_deref() {
                    None | Some("Running") => {}
                    Some("missing") => return Err("Tailscale is not installed".to_owned()),
                    Some(state) => return Err(state_words(state)),
                }
                let now = pace_cli::now_secs() as i64;
                Ok(demo
                    .devices
                    .iter()
                    .map(|d| Device {
                        short: short(&d.name),
                        name: d.name.clone(),
                        me: d.me,
                        online: d.online,
                        addresses: vec![d.address],
                        key_expires: d
                            .key_expires_in_days
                            .map(|days| (now + days * 86_400).max(0) as u64),
                        os: d.os.clone(),
                    })
                    .collect())
            }
            Self::System => {
                // The Tailscale in use here: the app's, or the one built
                // into Pace Remote (`pace_network::tailnet`).
                pace_network::tailnet::choose().await;
                let api = tailscale::here().ok_or("Tailscale is not installed")?;
                let status = api
                    .status()
                    .await
                    .map_err(|_| "Tailscale isn't answering".to_owned())?;
                if !status.running {
                    return Err(state_words(&status.state));
                }
                let me = status.me;
                let nodes = api.devices().await.map_err(|e| e.to_string())?;
                Ok(nodes
                    .into_iter()
                    .map(|n| Device {
                        short: short(&n.name),
                        me: n.stable_id == me.stable_id,
                        // Tailscale leaves Online out for this device.
                        online: n.online.unwrap_or(n.stable_id == me.stable_id),
                        addresses: n.addresses,
                        key_expires: n.key_expires,
                        os: n.os,
                        name: n.name,
                    })
                    .collect())
            }
        }
    }

    /// How names become addresses: the demo file's names first, then the
    /// tailnet, DNS and the local network, as the `pace` command does.
    pub fn resolver(&self, paths: &pace_cli::Paths) -> Resolver {
        let fleet = pace_cli::fleet_resolver(paths);
        match self {
            Self::System => fleet,
            Self::Demo(demo) => {
                let demo = demo.clone();
                Arc::new(move |input: String| {
                    let (demo, fleet) = (demo.clone(), fleet.clone());
                    Box::pin(async move {
                        let name = pace_cli::with_port(&input);
                        let host = host_part(&name);
                        let port = name
                            .rsplit_once(':')
                            .and_then(|(_, p)| p.parse::<u16>().ok())
                            .unwrap_or(pace_protocol::DEFAULT_PORT);
                        let found = demo.devices.iter().find(|d| {
                            host.eq_ignore_ascii_case(&d.name)
                                || host.eq_ignore_ascii_case(&short(&d.name))
                        });
                        match found {
                            Some(d) => Ok(Target {
                                addr: SocketAddr::new(d.address, d.port.unwrap_or(port)),
                                name,
                            }),
                            None => fleet(input).await,
                        }
                    })
                })
            }
        }
    }

    /// Where a demo device waits to join, or offers the fleet's key: its
    /// own loopback address, on the demo file's port. `None` outside a
    /// demo: Tailscale's address and the default port.
    pub fn demo_join_listen(&self) -> Option<SocketAddr> {
        match self {
            Self::Demo(demo) => Some(SocketAddr::new(
                demo.devices
                    .iter()
                    .find(|d| d.me)
                    .map_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), |d| d.address),
                demo.join_port.unwrap_or(pace_network::join::DEFAULT_PORT),
            )),
            Self::System => None,
        }
    }

    pub fn is_demo(&self) -> bool {
        matches!(self, Self::Demo(..))
    }

    /// Where this device's host listens in a demo: the demo file's own
    /// entry, when it gives a port. `None` means the host's default (its
    /// tailnet address).
    pub fn demo_listen(&self) -> Option<SocketAddr> {
        match self {
            Self::Demo(demo) => demo
                .devices
                .iter()
                .find(|d| d.me)
                .and_then(|d| Some(SocketAddr::new(d.address, d.port?))),
            Self::System => None,
        }
    }

    /// The text with the demo file's replacements made.
    pub fn redact(&self, text: &str) -> String {
        let mut text = text.to_owned();
        if let Self::Demo(demo) = self {
            for (from, to) in demo.replace.iter() {
                text = text.replace(from.as_str(), to);
            }
        }
        text
    }
}

fn short(name: &str) -> String {
    name.split('.').next().unwrap_or(name).to_owned()
}

/// Tailscale's backend state in words.
fn state_words(state: &str) -> String {
    match state {
        "NeedsLogin" => "Tailscale needs you to sign in".to_owned(),
        "Stopped" => "Tailscale is turned off".to_owned(),
        other => format!("Tailscale is not connected ({other})"),
    }
}
