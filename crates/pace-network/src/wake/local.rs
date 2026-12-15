//! This machine's network adapters, as waking needs them: hardware
//! address, kind, IPv4 network, the gateway's hardware address, and
//! whether each wakes the machine on a magic packet. Read from the
//! system's own tools without administrator rights; a setting that cannot
//! be read that way is [`WakeOn::Unknown`], not a guess.
//!
//! Tailscale's adapter, loopback and virtual adapters (containers,
//! bridges made by virtual machines) are left out: nothing wakes through
//! them.

use pace_protocol::wake::{Adapter, AdapterKind, WakeOn, format_mac, parse_mac};
use std::net::{Ipv4Addr, SocketAddr};

/// Test-only: the path of a JSON file that stands in for this machine's
/// adapters and says where every magic packet goes instead of a broadcast
/// address, so stand-in machines on one computer can be woken and the
/// packet watched without root. Read only by a build with pace-network's
/// `test-seams` feature, which no release turns on (scripts/ci.sh checks
/// that the release programs do not even hold the variable's name); see
/// docs/development.md.
#[cfg(feature = "test-seams")]
pub const TEST_SEAM: &str = "PACE_WAKE_TEST";

/// What the file `PACE_WAKE_TEST` names says (`test-seams` only).
#[derive(Debug, Default, serde::Deserialize)]
pub struct Seam {
    /// This machine's adapters, as a card lists them, each with an
    /// `address`.
    #[serde(default)]
    pub adapters: Vec<SeamAdapter>,
    /// Where packets go, `address:port`.
    pub send_to: Option<SocketAddr>,
}

/// An adapter as a stand-in's file describes it (`test-seams` only).
#[derive(Debug, serde::Deserialize)]
pub struct SeamAdapter {
    #[serde(flatten)]
    pub adapter: Adapter,
    pub address: Option<Ipv4Addr>,
}

/// The test seam: never, in a build without the `test-seams` feature.
#[cfg(not(feature = "test-seams"))]
pub fn seam() -> Option<Seam> {
    None
}

/// The test seam, when [`TEST_SEAM`] names a file that reads.
#[cfg(feature = "test-seams")]
pub fn seam() -> Option<Seam> {
    let path = std::env::var_os(TEST_SEAM)?;
    let text = std::fs::read_to_string(&path).ok()?;
    match serde_json::from_str(&text) {
        Ok(seam) => Some(seam),
        Err(e) => {
            tracing::warn!("{TEST_SEAM} names a file that does not read: {e}");
            None
        }
    }
}

/// This machine's adapters, or the test seam's stand-ins. Runs system
/// tools: call it off async threads.
pub fn read() -> Vec<Local> {
    if let Some(seam) = seam() {
        return seam
            .adapters
            .into_iter()
            .map(|a| Local {
                broadcast: a.adapter.broadcast.as_deref().and_then(|b| b.parse().ok()),
                address: a.address,
                adapter: a.adapter,
            })
            .collect();
    }
    system()
}

/// One adapter of this machine, with the address it has now (which the
/// card leaves out: a sender binds to it).
#[derive(Debug, Clone)]
pub struct Local {
    pub adapter: Adapter,
    pub address: Option<Ipv4Addr>,
    pub broadcast: Option<Ipv4Addr>,
}

/// The network `address/prefix` is on, as `network/prefix`, and its
/// broadcast address.
pub fn network(address: Ipv4Addr, prefix: u8) -> (String, Ipv4Addr) {
    let prefix = prefix.min(32);
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    };
    let net = u32::from(address) & mask;
    (
        format!("{}/{prefix}", Ipv4Addr::from(net)),
        Ipv4Addr::from(net | !mask),
    )
}

/// Builds a [`Local`] from what a system tool said.
#[cfg_attr(
    not(any(target_os = "linux", windows, target_os = "macos")),
    allow(dead_code)
)]
fn local(
    name: &str,
    mac: [u8; 6],
    kind: AdapterKind,
    ip: Option<(Ipv4Addr, u8)>,
    gateway: Option<String>,
    wake: WakeOn,
) -> Local {
    // Tailscale's and other carrier-grade NAT addresses are no local
    // network a packet can be broadcast on.
    let ip = ip.filter(|(a, _)| !(a.octets()[0] == 100 && (a.octets()[1] & 0xc0) == 64));
    let net = ip.map(|(a, p)| network(a, p));
    Local {
        adapter: Adapter {
            name: name.to_owned(),
            mac: format_mac(mac),
            kind,
            network: net.as_ref().map(|(n, _)| n.clone()),
            broadcast: net.as_ref().map(|(_, b)| b.to_string()),
            gateway: gateway
                .as_deref()
                .and_then(parse_mac)
                .map(format_mac)
                .filter(|_| ip.is_some()),
            wake,
        },
        address: ip.map(|(a, _)| a),
        broadcast: net.map(|(_, b)| b),
    }
}

/// A program's standard output, when it ran and succeeded. Never opens a
/// console window on Windows.
#[cfg_attr(
    not(any(target_os = "linux", windows, target_os = "macos")),
    allow(dead_code)
)]
fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "linux")]
fn system() -> Vec<Local> {
    use serde_json::Value;
    use std::path::Path;
    let Some(links) = output("ip", &["-j", "addr", "show"])
        .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
    else {
        return Vec::new();
    };
    // The IPv4 address of each interface by name: a wired adapter
    // enslaved to a bridge has its address on the bridge.
    let ipv4 = |name: &str| -> Option<(Ipv4Addr, u8)> {
        let link = links.iter().find(|l| l["ifname"] == name)?;
        link["addr_info"].as_array()?.iter().find_map(|a| {
            (a["family"] == "inet").then_some(())?;
            Some((
                a["local"].as_str()?.parse().ok()?,
                a["prefixlen"].as_u64()? as u8,
            ))
        })
    };
    // The default route's gateway, by the interface it leaves by, and
    // the gateway's hardware address from the neighbor table.
    let neighbors: Vec<Value> = output("ip", &["-j", "neigh", "show"])
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let routes: Vec<Value> = output("ip", &["-j", "-4", "route", "show", "default"])
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let gateway = |dev: &str| -> Option<String> {
        let route = routes.iter().find(|r| r["dev"] == dev)?;
        let ip = route["gateway"].as_str()?;
        neighbors
            .iter()
            .find(|n| n["dst"] == ip && n["dev"] == dev)?["lladdr"]
            .as_str()
            .map(str::to_owned)
    };
    let mut out = Vec::new();
    for link in &links {
        let (Some(name), Some(mac)) = (
            link["ifname"].as_str(),
            link["address"].as_str().and_then(parse_mac),
        ) else {
            continue;
        };
        let sys = Path::new("/sys/class/net").join(name);
        // Physical adapters have a device behind them.
        if link["link_type"] != "ether" || !sys.join("device").exists() {
            continue;
        }
        let wireless = sys.join("wireless").exists() || sys.join("phy80211").exists();
        let via = link["master"].as_str().unwrap_or(name);
        let ip = ipv4(name).or_else(|| ipv4(via));
        let (kind, wake) = if wireless {
            (AdapterKind::Wireless, wowlan(&sys))
        } else {
            (AdapterKind::Wired, wake_on_lan(name, &sys))
        };
        out.push(local(name, mac, kind, ip, gateway(via), wake));
    }
    out
}

/// A wired adapter's Wake-on setting: `ethtool` where it answers without
/// root, else the device's wakeup flag, which the drivers set with it.
#[cfg(target_os = "linux")]
fn wake_on_lan(name: &str, sys: &std::path::Path) -> WakeOn {
    if let Some(text) = output("ethtool", &[name]) {
        let value = |label: &str| {
            text.lines()
                .map(str::trim)
                .find_map(|l| l.strip_prefix(label))
                .map(|v| v.trim().to_owned())
        };
        let supports = value("Supports Wake-on:");
        if let Some(on) = value("Wake-on:") {
            return if on.contains('g') {
                WakeOn::On
            } else if supports.is_some_and(|s| !s.contains('g')) {
                WakeOn::Unsupported
            } else {
                WakeOn::Off
            };
        }
    }
    match std::fs::read_to_string(sys.join("device/power/wakeup")) {
        Ok(v) if v.trim() == "enabled" => WakeOn::On,
        Ok(v) if v.trim() == "disabled" => WakeOn::Off,
        _ => WakeOn::Unknown,
    }
}

/// A wireless adapter's Wake-on-WLAN setting, from `iw`.
#[cfg(target_os = "linux")]
fn wowlan(sys: &std::path::Path) -> WakeOn {
    let Some(phy) = std::fs::read_to_string(sys.join("phy80211/name")).ok() else {
        return WakeOn::Unknown;
    };
    let phy = phy.trim();
    let Some(info) = output("iw", &["phy", phy, "info"]) else {
        return WakeOn::Unknown;
    };
    if !info.contains("magic packet") {
        return WakeOn::Unsupported;
    }
    match output("iw", &["phy", phy, "wowlan", "show"]) {
        Some(s) if s.contains("magic packet") => WakeOn::On,
        Some(s) if s.contains("disabled") => WakeOn::Off,
        _ => WakeOn::Unknown,
    }
}

/// This machine's adapters, from PowerShell's network cmdlets: the
/// physical adapters, their IPv4 addresses, the default gateways'
/// neighbors, and each adapter's Wake on Magic Packet setting; and
/// `powercfg`'s list of devices allowed to wake the computer.
#[cfg(windows)]
fn system() -> Vec<Local> {
    use serde_json::Value;
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'SilentlyContinue'
$gw = @{}
foreach ($r in Get-NetRoute -DestinationPrefix '0.0.0.0/0') {
  $n = Get-NetNeighbor -IPAddress $r.NextHop -InterfaceIndex $r.ifIndex | Select-Object -First 1
  if ($n) { $gw[[int]$r.ifIndex] = $n.LinkLayerAddress }
}
$list = foreach ($a in Get-NetAdapter -Physical) {
  $ip = Get-NetIPAddress -InterfaceIndex $a.ifIndex -AddressFamily IPv4 | Select-Object -First 1
  $pm = Get-NetAdapterPowerManagement -Name $a.Name
  [pscustomobject]@{
    name = $a.Name; desc = $a.InterfaceDescription; mac = $a.MacAddress
    media = [string]$a.PhysicalMediaType; ip = $ip.IPAddress; prefix = $ip.PrefixLength
    gateway = $gw[[int]$a.ifIndex]; magic = [string]$pm.WakeOnMagicPacket
  }
}
ConvertTo-Json -Compress -InputObject @($list)
"#;
    let Some(list) = output(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", SCRIPT],
    )
    .and_then(|t| serde_json::from_str::<Vec<Value>>(t.trim()).ok()) else {
        return Vec::new();
    };
    // The devices Windows lets wake it: Wake on Magic Packet does nothing
    // unless the adapter is also allowed to wake the computer.
    let armed = output("powercfg", &["/devicequery", "wake_armed"]);
    let mut out = Vec::new();
    for a in &list {
        let (Some(name), Some(mac)) = (a["name"].as_str(), a["mac"].as_str().and_then(parse_mac))
        else {
            continue;
        };
        let media = a["media"].as_str().unwrap_or_default();
        let kind = if media.contains("802.11") {
            AdapterKind::Wireless
        } else if media.contains("802.3") {
            AdapterKind::Wired
        } else {
            AdapterKind::Other
        };
        let desc = a["desc"].as_str().unwrap_or_default();
        let allowed = armed
            .as_deref()
            .map(|t| t.lines().any(|l| l.trim() == desc));
        let wake = match (a["magic"].as_str().unwrap_or_default(), allowed) {
            ("Enabled", Some(false)) => WakeOn::Off,
            ("Enabled", _) => WakeOn::On,
            ("Disabled", _) => WakeOn::Off,
            ("Unsupported", _) => WakeOn::Unsupported,
            _ => WakeOn::Unknown,
        };
        let ip = a["ip"]
            .as_str()
            .and_then(|i| i.parse().ok())
            .zip(a["prefix"].as_u64().map(|p| p as u8));
        let gateway = a["gateway"].as_str().map(str::to_owned);
        out.push(local(name, mac, kind, ip, gateway, wake));
    }
    out
}

/// This machine's adapters: the hardware ports `networksetup` lists,
/// `ifconfig` for each one's address, the default route's gateway from
/// `route` and `arp`, and `pmset`'s Wake for network access (`womp`).
#[cfg(target_os = "macos")]
fn system() -> Vec<Local> {
    let Some(ports) = output("networksetup", &["-listallhardwareports"]) else {
        return Vec::new();
    };
    let womp = output("pmset", &["-g"]).and_then(|t| {
        t.lines().find_map(|l| {
            let mut w = l.split_whitespace();
            (w.next()? == "womp").then(|| w.next().map(|v| v == "1"))?
        })
    });
    let route = output("route", &["-n", "get", "default"]).unwrap_or_default();
    let field = |text: &str, label: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(label))
            .map(|v| v.trim().to_owned())
    };
    let (gw_ip, gw_dev) = (field(&route, "gateway:"), field(&route, "interface:"));
    let gw_mac = gw_ip.as_deref().and_then(|ip| {
        // `? (192.168.1.1) at aa:bb:cc:dd:ee:ff on en0 ifscope [ethernet]`
        let line = output("arp", &["-n", ip])?;
        let mut words = line.split_whitespace();
        words.find(|w| *w == "at")?;
        words.next().map(str::to_owned)
    });
    let mut out = Vec::new();
    for block in ports.split("\n\n") {
        let (Some(port), Some(dev)) = (field(block, "Hardware Port:"), field(block, "Device:"))
        else {
            continue;
        };
        if port.contains("Bridge") || port.contains("Bluetooth") {
            continue;
        }
        let Some(config) = output("ifconfig", &[&dev]) else {
            continue;
        };
        let Some(mac) = field(&config, "ether ").as_deref().and_then(parse_mac) else {
            continue;
        };
        // `inet 192.168.1.5 netmask 0xffffff00 broadcast 192.168.1.255`
        let ip = config.lines().map(str::trim).find_map(|l| {
            let mut w = l.split_whitespace();
            (w.next()? == "inet").then_some(())?;
            let address: Ipv4Addr = w.next()?.parse().ok()?;
            (w.next()? == "netmask").then_some(())?;
            let mask = u32::from_str_radix(w.next()?.trim_start_matches("0x"), 16).ok()?;
            Some((address, mask.count_ones() as u8))
        });
        let kind = if port == "Wi-Fi" || port == "AirPort" {
            AdapterKind::Wireless
        } else {
            AdapterKind::Wired
        };
        let wake = match womp {
            Some(true) => WakeOn::On,
            Some(false) => WakeOn::Off,
            None => WakeOn::Unknown,
        };
        let gateway = gw_mac
            .clone()
            .filter(|_| gw_dev.as_deref() == Some(dev.as_str()));
        out.push(local(&dev, mac, kind, ip, gateway, wake));
    }
    out
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn system() -> Vec<Local> {
    Vec::new()
}

/// What kind of machine this is, from its firmware.
#[cfg(target_os = "linux")]
pub fn chassis() -> pace_protocol::wake::Chassis {
    std::fs::read_to_string("/sys/class/dmi/id/chassis_type")
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .map_or_else(Default::default, pace_protocol::wake::Chassis::of_smbios)
}

/// What kind of machine this is: the platform role Windows reads from the
/// firmware.
#[cfg(windows)]
pub fn chassis() -> pace_protocol::wake::Chassis {
    use pace_protocol::wake::Chassis;
    use windows::Win32::System::Power::{
        POWER_PLATFORM_ROLE_V2, PlatformRoleAppliancePC, PlatformRoleDesktop,
        PlatformRoleEnterpriseServer, PlatformRoleMobile, PlatformRolePerformanceServer,
        PlatformRoleSOHOServer, PlatformRoleSlate, PlatformRoleWorkstation,
        PowerDeterminePlatformRoleEx,
    };
    // SAFETY: takes a plain value and returns one.
    let role = unsafe { PowerDeterminePlatformRoleEx(POWER_PLATFORM_ROLE_V2) };
    if [PlatformRoleMobile, PlatformRoleSlate].contains(&role) {
        Chassis::Laptop
    } else if [
        PlatformRoleEnterpriseServer,
        PlatformRoleSOHOServer,
        PlatformRolePerformanceServer,
    ]
    .contains(&role)
    {
        Chassis::Server
    } else if [
        PlatformRoleDesktop,
        PlatformRoleWorkstation,
        PlatformRoleAppliancePC,
    ]
    .contains(&role)
    {
        Chassis::Desktop
    } else {
        Chassis::Unknown
    }
}

/// What kind of machine this is: a Mac with a battery is a laptop, and
/// every other Mac a desktop.
#[cfg(target_os = "macos")]
pub fn chassis() -> pace_protocol::wake::Chassis {
    use pace_protocol::wake::Chassis;
    match std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "batt"])
        .output()
    {
        Ok(out) if out.status.success() => {
            if String::from_utf8_lossy(&out.stdout).contains("InternalBattery") {
                Chassis::Laptop
            } else {
                Chassis::Desktop
            }
        }
        _ => Chassis::Unknown,
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn chassis() -> pace_protocol::wake::Chassis {
    Default::default()
}
