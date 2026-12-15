//! How this computer is reached right now: each way its running host
//! listens, kept in `reached.json` in the host's folder for `fleet
//! doctor` and the app to read, and taken away when the host stops.

use pace_network::reach::Way;
use std::{net::SocketAddr, path::Path};

const FILE: &str = "reached.json";
const LOCAL_FILE: &str = "local.addr";

/// One way the running host listens.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reached {
    /// `tailscale`, `built-in`, `lan`, `open` or `given` (`Way::id`).
    pub way: String,
    pub address: String,
}

impl Reached {
    /// What a person calls the way.
    pub fn label(&self) -> &'static str {
        match self.way.as_str() {
            "tailscale" => Way::Tailscale.label(),
            "built-in" => Way::BuiltIn.label(),
            "lan" => Way::Lan.label(),
            "open" => Way::Open.label(),
            _ => Way::Given.label(),
        }
    }
}

pub fn record(data_dir: &Path, places: &[(Way, SocketAddr)]) {
    let list: Vec<Reached> = places
        .iter()
        .map(|(way, addr)| Reached {
            way: way.id().to_owned(),
            address: addr.to_string(),
        })
        .collect();
    if let Ok(text) = serde_json::to_vec_pretty(&list) {
        let _ = std::fs::write(data_dir.join(FILE), text);
    }
}

pub fn clear(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(FILE));
    let _ = std::fs::remove_file(data_dir.join(LOCAL_FILE));
}

/// Records the host's loopback-only address so local management tools
/// (Invite a Guest, Recent Activity) reach this computer directly without
/// hairpinning over Tailscale or the network.
pub fn record_local(data_dir: &Path, addr: SocketAddr) {
    let _ = std::fs::write(data_dir.join(LOCAL_FILE), addr.to_string());
}

/// The host's loopback-only address, when it is running.
#[cfg(unix)]
pub fn read_local(data_dir: &Path) -> Option<SocketAddr> {
    let addr: SocketAddr = std::fs::read_to_string(data_dir.join(LOCAL_FILE))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    addr.ip().is_loopback().then_some(addr)
}

/// The ways the host that is running now listens; empty when none runs.
pub fn read(data_dir: &Path) -> Vec<Reached> {
    std::fs::read(data_dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}
