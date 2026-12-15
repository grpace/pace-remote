//! Which hosts in the list answer, for the lamps beside them: a light
//! check, never a session. A fleet host is asked for its roster, as `fleet
//! sync` does, so a newer roster arrives on the way.
use crate::{Device, fleet::exchange_checked, runtime};
use std::time::Duration;

/// How long a host has to answer before it counts as offline.
const WAIT: Duration = Duration::from_secs(5);

/// What one host said.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum Reach {
    /// It answered and would admit this device. `open_on` are the roster's
    /// names for the other devices that have its screen open, as it said,
    /// in the order they joined, and `guests` the names its guests watching
    /// gave themselves: opening it joins them ([`open_on_label`] says it
    /// on a card).
    Ready {
        /// The other devices that have its screen open, in the order they
        /// joined.
        open_on: Vec<String>,
        /// The guests that have its screen open, by the names they gave.
        guests: Vec<String>,
    },
    /// No answer in time: off, asleep, or on no network this device
    /// shares with it.
    Offline,
    /// It answered but would not let this device in; `why` says what to do.
    Refused {
        /// What to do about it.
        why: String,
    },
}

/// One host's answer, by its address in the host list.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostCheck {
    /// The host's address in the host list.
    pub address: String,
    /// How it answered.
    pub reach: Reach,
    /// What the computer said it serves besides its screen: whether it
    /// said at all (a fleet computer that answered), and its SSH port
    /// when SSH is on. The terminal and files need SSH.
    pub services_known: bool,
    /// Its SSH port, when SSH is on.
    pub ssh_port: Option<u16>,
    /// The way it was reached, where it labels something: "Tailscale",
    /// "Built-In Tailscale", "Local Network", "Internet". Empty when it
    /// was not reached, and for this computer itself.
    pub way: String,
}

/// What a device's card says it is for, under its name, on every
/// platform: an admin device says so; any other device is a device.
#[uniffi::export]
pub fn device_role(admin: bool) -> String {
    if admin { "Admin Device" } else { "Device" }.to_owned()
}

/// What a computer's card says while other devices have it open, its
/// guests named as guests: "Open on laptop", "Open on Guest Sam (Phone)",
/// "Open on laptop and Guest Sam (Phone)", "Open on 3 Devices", "Open on 3
/// Devices With a Guest". Empty when none has. The same words in every
/// app.
#[uniffi::export]
pub fn open_on_label(open_on: Vec<String>, guests: Vec<String>) -> String {
    let named: Vec<String> = open_on
        .iter()
        .cloned()
        .chain(guests.iter().map(|g| format!("Guest {g}")))
        .collect();
    match (named.as_slice(), guests.len()) {
        ([], _) => String::new(),
        ([one], _) => format!("Open on {one}"),
        ([one, two], _) => format!("Open on {one} and {two}"),
        (more, 0) => format!("Open on {} Devices", more.len()),
        (more, 1) => format!("Open on {} Devices With a Guest", more.len()),
        (more, g) => format!("Open on {} Devices With {g} Guests", more.len()),
    }
}

/// What a device's name says it is, for its icon until the device says
/// itself: matched on whole words, so "Raspberry Pi" and "nas-2" are
/// servers and "Dad's Pixel" is a phone, not a server for the "pi" in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NamedKind {
    /// The name says nothing.
    Unsaid,
    Server,
    Laptop,
    Phone,
    Tablet,
}

/// What `name` says its device is (`NamedKind`). Give it the name as
/// people typed it and the fleet's name both: either may say it.
#[uniffi::export]
pub fn named_kind(name: String) -> NamedKind {
    let name = name.to_lowercase();
    // Words, each without a number at its end: "pi4", "nas2".
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()))
        .filter(|w| !w.is_empty())
        .collect();
    let is = |list: &[&str]| words.iter().any(|w| list.contains(w));
    let within = |list: &[&str]| words.iter().any(|w| list.iter().any(|l| w.contains(l)));
    if within(&["server"]) || is(&["nas", "srv", "pi", "vps", "homelab"]) {
        NamedKind::Server
    } else if within(&["laptop", "book", "thinkpad"]) || is(&["xps"]) {
        NamedKind::Laptop
    } else if within(&["phone", "pixel", "galaxy"]) {
        NamedKind::Phone
    } else if within(&["tablet", "ipad"]) || is(&["tab"]) {
        NamedKind::Tablet
    } else {
        NamedKind::Unsaid
    }
}

#[uniffi::export]
impl Device {
    /// What each computer last said when it answered here, by its name:
    /// what its card keeps showing once it stops answering.
    pub fn last_seen(&self) -> std::collections::HashMap<String, crate::LastSeen> {
        crate::last_seen::all(self.fleet_dir().path())
    }

    /// Asks every host in the list whether it answers, all at once, in at
    /// most a few seconds. Blocks; call it off the main thread.
    pub fn check_hosts(&self) -> Vec<HostCheck> {
        let entries = self.host_entries();
        let names: std::collections::HashMap<String, String> = entries
            .iter()
            .map(|h| (h.address.clone(), h.name.clone()))
            .collect();
        let dir = self.fleet_dir();
        let kept_in = dir.path().to_owned();
        let code = self.fleet_name();
        // This device's own name in the fleet: its own session is not
        // another device's.
        let own = self.identity().fingerprint();
        // Which Tailscale this device uses now, asked here too so that a
        // device with no computers yet still notices a sign-in.
        runtime().block_on(pace_network::tailnet::choose_lately(dir.path()));
        let fleet = dir.load().ok().flatten();
        let me = fleet
            .as_ref()
            .and_then(|f| f.roster.member_with(&own).map(|m| m.name.clone()));
        // The devices a card says it is open on, as people named them.
        let shown = std::sync::Arc::new(crate::here::Shown::of(fleet.as_ref()));
        runtime().block_on(async {
            let jobs: Vec<_> = entries
                .into_iter()
                .map(|host| {
                    let (dir, identity, code) = (dir.clone(), self.identity(), code.clone());
                    let (address, key) = (host.address.clone(), host.address.clone());
                    let job = async move {
                        exchange_checked(dir, identity, address, code)
                            .await
                            .map(|x| {
                                x.services
                                    .map(|s| (s.ssh, s.viewers, s.version, s.asking, s.guests))
                            })
                            // Not Admitted only when it said so: a name
                            // not found or a dropped connection is not an
                            // answer.
                            .map_err(|e| (e.why, e.refused))
                    };
                    (key, tokio::spawn(tokio::time::timeout(WAIT, job)))
                })
                .collect();
            let mut out = Vec::new();
            for (address, job) in jobs {
                let mut services = None;
                let mut version = None;
                let reach = match job.await {
                    Ok(Ok(Ok(said))) => {
                        let open_on = said
                            .as_ref()
                            .map(|(_, viewers, _, _, _)| viewers.as_slice())
                            .unwrap_or_default()
                            .iter()
                            .take(pace_protocol::control::MAX_VIEWERS)
                            // A peer's words: plain text, cut short.
                            .map(|n| pace_protocol::text::shown_within(n, 64).into_owned())
                            .filter(|n| !n.is_empty() && Some(n) != me.as_ref())
                            .map(|n| shown.name(&n))
                            .collect();
                        // Strangers' words, as plain text.
                        let guests = said
                            .as_ref()
                            .map(|(.., guests)| guests.as_slice())
                            .unwrap_or_default()
                            .iter()
                            .take(pace_protocol::control::MAX_VIEWERS)
                            .map(|n| pace_protocol::guest::shown_name(n))
                            .filter(|n| !n.is_empty())
                            .collect();
                        if let Some((ssh, _, said_version, asking, _)) = said {
                            services = Some(ssh);
                            version = Some(said_version);
                            // Someone knocking: said here too, wherever
                            // the invite was made.
                            if let Some(name) = names.get(&address) {
                                self.heard_knocks(name, &asking);
                            }
                        }
                        Reach::Ready { open_on, guests }
                    }
                    Ok(Err(_)) => Reach::Offline,
                    Ok(Ok(Err((_, false)))) => Reach::Offline,
                    Ok(Ok(Err((why, true)))) => Reach::Refused { why },
                    Err(e) => Reach::Refused { why: e.to_string() },
                };
                let way = match (&reach, crate::ways::last(&address)) {
                    (Reach::Ready { .. }, Some(way)) if way != pace_network::reach::Way::Given => {
                        way.label().to_owned()
                    }
                    _ => String::new(),
                };
                // What stays on its card once it stops answering.
                if matches!(reach, Reach::Ready { .. })
                    && let Some(name) = names.get(&address)
                {
                    crate::last_seen::note(
                        &kept_in,
                        name,
                        crate::LastSeen {
                            at: crate::last_seen::now_secs(),
                            way: way.clone(),
                            version,
                            ssh_known: services.is_some(),
                            ssh_port: services.flatten(),
                        },
                    );
                }
                out.push(HostCheck {
                    address,
                    way,
                    reach,
                    services_known: services.is_some(),
                    ssh_port: services.flatten(),
                });
            }
            out
        })
    }
}
