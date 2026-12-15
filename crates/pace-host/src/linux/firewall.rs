//! Whether this Linux computer's own firewall lets a caller from outside
//! reach a UDP port: read before a guest's port is asked of the router
//! (`crate::router`), and by `pace doctor`.
//!
//! Two firewall front ends are read, as far as they can be without root:
//! - **firewalld** (Fedora, RHEL, openSUSE) over D-Bus, which any user may
//!   ask: the zone of each interface with a default route, its target,
//!   ports and services.
//! - **ufw** (Ubuntu, Mint) from its files: whether it is on and its
//!   default for incoming packets are readable by anyone, its rules only
//!   by root on most systems.
//!
//! Anything else (nftables or iptables rules of their own) is read only as
//! root, and then only for whether anything filters incoming packets.
//! What cannot be read is said to be unknown, never guessed.

use std::{collections::BTreeSet, path::Path};

/// What the firewall does with a caller from outside at a port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Let in; the words say why.
    Allows(String),
    /// Dropped or refused; the words say by what, and how to allow it.
    Blocks { why: String, fix: String },
    /// Could not be read; the words say why.
    Unknown(String),
}

/// What the firewall does with a caller from outside at UDP `port`.
pub fn udp_from_outside(port: u16) -> Verdict {
    if let Some(verdict) = firewalld(port) {
        return verdict;
    }
    if let Some(verdict) = ufw(port, Path::new("/etc")) {
        return verdict;
    }
    nftables(port)
}

// ---------------------------------------------------------------------
// firewalld

const FIREWALLD: &str = "org.fedoraproject.FirewallD1";
const FIREWALLD_PATH: &str = "/org/fedoraproject/FirewallD1";

type Settings = std::collections::HashMap<String, zbus::zvariant::OwnedValue>;

/// `None` when firewalld is not running.
fn firewalld(port: u16) -> Option<Verdict> {
    let bus = zbus::blocking::Connection::system().ok()?;
    let running = zbus::blocking::fdo::DBusProxy::new(&bus)
        .ok()?
        .name_has_owner(FIREWALLD.try_into().ok()?)
        .ok()?;
    if !running {
        return None;
    }
    let call = |interface: &str, method: &str, arg: &str| {
        bus.call_method(
            Some(FIREWALLD),
            FIREWALLD_PATH,
            Some(interface),
            method,
            &(arg,),
        )
    };
    let interfaces = default_route_interfaces();
    if interfaces.is_empty() {
        return Some(Verdict::Unknown(
            "firewalld is running, but this computer has no default route to read a zone for"
                .to_owned(),
        ));
    }
    let zone_interface = format!("{FIREWALLD}.zone");
    let mut zones = BTreeSet::new();
    for interface in &interfaces {
        let zone = call(&zone_interface, "getZoneOfInterface", interface)
            .and_then(|reply| reply.body().deserialize::<String>())
            .ok()
            .filter(|z| !z.is_empty());
        let zone = match zone {
            Some(zone) => zone,
            // An interface no zone names is in the default zone.
            None => match bus
                .call_method(
                    Some(FIREWALLD),
                    FIREWALLD_PATH,
                    Some(FIREWALLD),
                    "getDefaultZone",
                    &(),
                )
                .and_then(|reply| reply.body().deserialize::<String>())
            {
                Ok(zone) => zone,
                Err(e) => {
                    return Some(Verdict::Unknown(format!(
                        "firewalld is running, but would not say its default zone: {e}"
                    )));
                }
            },
        };
        zones.insert(zone);
    }
    let mut allowed = Vec::new();
    for zone in &zones {
        let settings = match call(&zone_interface, "getZoneSettings2", zone)
            .and_then(|reply| reply.body().deserialize::<Settings>())
        {
            Ok(settings) => settings,
            Err(e) => {
                return Some(Verdict::Unknown(format!(
                    "firewalld would not show its zone {zone}: {e}"
                )));
            }
        };
        let services_of = |service: &str| -> Vec<(String, String)> {
            bus.call_method(
                Some(FIREWALLD),
                FIREWALLD_PATH,
                Some(FIREWALLD),
                "getServiceSettings2",
                &(service,),
            )
            .and_then(|reply| reply.body().deserialize::<Settings>())
            .ok()
            .and_then(|s| ports_in(s.get("ports")))
            .unwrap_or_default()
        };
        match zone_lets_in(zone, &settings, port, services_of) {
            Ok(why) => allowed.push(why),
            Err(verdict) => return Some(verdict),
        }
    }
    Some(Verdict::Allows(format!("firewalld {}", allowed.join("; "))))
}

/// A setting's `a(ss)` list of ports and their protocols.
fn ports_in(value: Option<&zbus::zvariant::OwnedValue>) -> Option<Vec<(String, String)>> {
    value?.try_clone().ok()?.try_into().ok()
}

/// Whether `zone` lets UDP `port` in from anywhere: why it does, or the
/// verdict that it does not (or cannot be told).
fn zone_lets_in(
    zone: &str,
    settings: &Settings,
    port: u16,
    services_of: impl Fn(&str) -> Vec<(String, String)>,
) -> Result<String, Verdict> {
    let text =
        |key: &str| -> Option<String> { settings.get(key)?.try_clone().ok()?.try_into().ok() };
    let target = text("target").unwrap_or_else(|| "default".to_owned());
    if target == "ACCEPT" {
        return Ok(format!("zone {zone} accepts everything"));
    }
    let ports = ports_in(settings.get("ports")).unwrap_or_default();
    if ports
        .iter()
        .any(|(p, proto)| proto == "udp" && in_range(p, port))
    {
        return Ok(format!("zone {zone} allows UDP port {port}"));
    }
    let services: Vec<String> = settings
        .get("services")
        .and_then(|v| v.try_clone().ok()?.try_into().ok())
        .unwrap_or_default();
    for service in &services {
        if services_of(service)
            .iter()
            .any(|(p, proto)| proto == "udp" && in_range(p, port))
        {
            return Ok(format!("zone {zone} allows UDP port {port} as {service}"));
        }
    }
    let rich: Vec<String> = settings
        .get("rich_rules")
        .and_then(|v| v.try_clone().ok()?.try_into().ok())
        .unwrap_or_default();
    if !rich.is_empty() {
        return Err(Verdict::Unknown(format!(
            "firewalld's zone {zone} does not list UDP port {port}, and has rich rules this \
             check does not read"
        )));
    }
    Err(Verdict::Blocks {
        why: format!("firewalld's zone {zone} does not let UDP port {port} in"),
        fix: format!(
            "Run `sudo firewall-cmd --permanent --zone={zone} --add-port={port}/udp` and then \
             `sudo firewall-cmd --reload`."
        ),
    })
}

/// Whether `spec` ("47601", "1025-65535") holds `port`.
fn in_range(spec: &str, port: u16) -> bool {
    let (low, high) = spec.split_once(['-', ':']).unwrap_or((spec, spec));
    match (low.trim().parse::<u16>(), high.trim().parse::<u16>()) {
        (Ok(low), Ok(high)) => (low..=high).contains(&port),
        _ => false,
    }
}

/// The interfaces that carry the default routes, IPv4 and IPv6.
fn default_route_interfaces() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    // IPv4: Iface Destination Gateway ..., a destination of 0 is default.
    if let Ok(table) = std::fs::read_to_string("/proc/net/route") {
        for line in table.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() > 7 && fields[1] == "00000000" && fields[7] == "00000000" {
                found.insert(fields[0].to_owned());
            }
        }
    }
    // IPv6: destination, its length, ..., the interface last.
    if let Ok(table) = std::fs::read_to_string("/proc/net/ipv6_route") {
        for line in table.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() == 10
                && fields[0].bytes().all(|b| b == b'0')
                && fields[1] == "00"
                && fields[9] != "lo"
            {
                found.insert(fields[9].to_owned());
            }
        }
    }
    found
}

// ---------------------------------------------------------------------
// ufw

/// `None` when ufw is not installed or is off. `etc` is `/etc`.
fn ufw(port: u16, etc: &Path) -> Option<Verdict> {
    let conf = std::fs::read_to_string(etc.join("ufw/ufw.conf")).ok()?;
    if !conf
        .lines()
        .any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes"))
    {
        return None;
    }
    let fix = format!("Run `sudo ufw allow {port}/udp`.");
    let policy = std::fs::read_to_string(etc.join("default/ufw"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("DEFAULT_INPUT_POLICY=")
                    .map(|v| v.trim_matches('"').to_owned())
            })
        });
    if policy.as_deref() == Some("ACCEPT") {
        return Some(Verdict::Allows(
            "ufw is on and accepts incoming packets by default".to_owned(),
        ));
    }
    let mut unread = false;
    for file in ["ufw/user.rules", "ufw/user6.rules"] {
        match std::fs::read_to_string(etc.join(file)) {
            Ok(rules) => {
                if let Some(allows) = ufw_rule(&rules, port) {
                    return Some(if allows {
                        Verdict::Allows(format!("ufw allows UDP port {port}"))
                    } else {
                        Verdict::Blocks {
                            why: format!("ufw has a rule denying UDP port {port}"),
                            fix: format!(
                                "Run `sudo ufw status numbered`, delete the rule denying port \
                                 {port}, then `sudo ufw allow {port}/udp`."
                            ),
                        }
                    });
                }
            }
            Err(_) => unread = true,
        }
    }
    if unread {
        return Some(Verdict::Unknown(format!(
            "ufw is on, and its rules can only be read as root: `sudo ufw status` shows \
             whether UDP port {port} is allowed"
        )));
    }
    Some(Verdict::Blocks {
        why: format!("ufw is on and has no rule letting UDP port {port} in"),
        fix,
    })
}

/// What the first of ufw's rules that covers UDP `port` from anywhere
/// does: `Some(true)` to let it in. Each rule has a line
/// `### tuple ### allow udp 47601 0.0.0.0/0 any 0.0.0.0/0 in`.
fn ufw_rule(rules: &str, port: u16) -> Option<bool> {
    for line in rules.lines() {
        let Some(tuple) = line.trim().strip_prefix("### tuple ###") else {
            continue;
        };
        let fields: Vec<&str> = tuple.split_whitespace().collect();
        let [action, proto, dport, _dst, _sport, src, ..] = fields[..] else {
            continue;
        };
        let direction = fields.last().copied().unwrap_or_default();
        let anywhere = matches!(src, "0.0.0.0/0" | "::/0" | "any");
        if direction != "in"
            || !anywhere
            || !matches!(proto, "udp" | "any")
            || !dport.split(',').any(|p| in_range(p, port))
        {
            continue;
        }
        let action = action.split('_').next().unwrap_or(action);
        return Some(matches!(action, "allow" | "limit"));
    }
    None
}

// ---------------------------------------------------------------------
// nftables

fn nftables(port: u16) -> Verdict {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return Verdict::Unknown(format!(
            "neither firewalld nor ufw is running, and any other firewall (nftables, \
             iptables) can only be read as root: run `sudo pace doctor` to read it, or make \
             sure UDP port {port} is let in"
        ));
    }
    let listed = std::process::Command::new("nft")
        .args(["list", "ruleset"])
        .output();
    let ruleset = match listed {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        // No nft program: nothing to read it with, and nothing set it up.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Verdict::Allows("no firewall front end or nftables is installed".to_owned());
        }
        _ => return Verdict::Unknown("nftables' rules could not be listed".to_owned()),
    };
    if filters_input(&ruleset) {
        Verdict::Unknown(format!(
            "nftables has rules for incoming packets that this check does not read: make \
             sure they let UDP port {port} in"
        ))
    } else {
        Verdict::Allows("nothing filters incoming packets".to_owned())
    }
}

/// Whether any chain on the input hook drops by default or has a rule
/// that drops or refuses.
fn filters_input(ruleset: &str) -> bool {
    let mut in_input = false;
    for line in ruleset.lines() {
        let line = line.trim();
        if line.starts_with("chain ") {
            in_input = false;
        } else if line.contains("hook input") {
            in_input = true;
            if line.contains("policy drop") || line.contains("policy reject") {
                return true;
            }
        } else if in_input
            && line
                .split_whitespace()
                .any(|word| word == "drop" || word == "reject")
        {
            return true;
        }
    }
    false
}
