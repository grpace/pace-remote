//! The Windows Firewall rules that let a fleet's devices reach the host:
//! for each way in that is on, one for the stream (UDP) and, for a host that
//! serves SSH, one for SSH (TCP). The tailnet's rules admit Tailscale's
//! addresses; Local Network's admit this PC's own subnets; Open to the
//! Internet's admit any address. The fleet's device keys are the lock on
//! all three.
//!
//! Windows Firewall drops inbound UDP to a program until a rule allows it,
//! and the first time a program listens it may ask the user, whose answer
//! becomes rules for every address (Allow) or a block that beats any allow
//! rule (Cancel). `pace share firewall --add` instead writes one rule: UDP,
//! to this program, on the host's port, from Tailscale's address ranges
//! only, and removes the inbound rules that prompt left for this program.
//! The host also binds to its tailnet address alone, and Windows refuses a
//! packet for that address arriving on any other interface, so the rule is
//! the second of two locks, not the only one.
//!
//! The Tailscale app for Windows adds rules of its own, `Tailscale-In`,
//! that let anything in to the machine's tailnet addresses on Domain and
//! Private networks. Where they apply, the host is reachable without this
//! rule; it is still needed where the tailnet's network is Public, or
//! where those rules are gone.
//!
//! SSH's rule is written by `pace share firewall --add --ssh`, in the same
//! form for TCP and the SSH port. `--local-network` and `--open-to-internet`
//! write or remove that way's rules alone; the app does that, with an
//! administrator's approval, when its switch is turned on or off.
//!
//! An admin device also answers its own devices about the fleet's roster
//! (`pace_network::door`), from whichever of the host, the app and `pace door`
//! is running. A firewall rule is per program, so `--add` writes one for
//! each, from the tailnet and this PC's own subnets.
//!
//! The rules are read and written through the firewall's COM interface
//! rather than `netsh`, whose output is translated into the system's
//! language.

use super::{
    convert::{address_list_has, port_list_has, tailnet_only},
    desktop::is_elevated,
};
use crate::settings::Resolved;
use anyhow::{Context, bail};
use pace_network::reach::Way;
use std::{net::IpAddr, path::Path};
use windows::{
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, VARIANT_TRUE},
        NetworkManagement::WindowsFirewall::{
            INetFwPolicy2, INetFwRule, INetFwRule3, INetFwRules, NET_FW_ACTION_ALLOW,
            NET_FW_ACTION_BLOCK, NET_FW_IP_PROTOCOL_TCP, NET_FW_IP_PROTOCOL_UDP,
            NET_FW_PROFILE_TYPE2, NET_FW_PROFILE2_ALL, NET_FW_PROFILE2_DOMAIN,
            NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN, NetFwPolicy2,
            NetFwRule,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, IDispatch,
            },
            Ole::IEnumVARIANT,
            Variant::{VARIANT, VT_DISPATCH, VariantClear},
        },
    },
    core::{BSTR, Interface},
};

/// The stream's rule's name, as Windows Firewall lists it.
pub const RULE_NAME: &str = "pace-host: viewers on the tailnet";

/// SSH's rule's name.
pub const SSH_RULE_NAME: &str = "pace-host: SSH from the tailnet";

/// The guest port's rule's name.
pub const GUEST_RULE_NAME: &str = "pace-host: guests with an invite";

/// The rule that lets guests elsewhere on the internet reach the guest
/// port, added only when asked for (`--guests-elsewhere`).
pub const GUEST_ELSEWHERE_RULE_NAME: &str = "pace-host: guests from elsewhere";

/// Where a guest may call from: the tailnet (a device the computer was
/// shared with) and this computer's own local networks.
pub const GUEST_ADDRESSES: &str = "100.64.0.0/10,fd7a:115c:a1e0::/48,LocalSubnet";

/// Local Network's rules: the stream, and SSH.
pub const LAN_RULE_NAME: &str = "pace-host: viewers on the local network";
pub const LAN_SSH_RULE_NAME: &str = "pace-host: SSH from the local network";

/// Open to the Internet's rules: the stream, and SSH.
pub const OPEN_RULE_NAME: &str = "pace-host: viewers from any address";
pub const OPEN_SSH_RULE_NAME: &str = "pace-host: SSH from any address";

/// The viewer only ever dials out, and its replies come back on the flow
/// it opened. Windows still asks about a program's first socket unless a
/// rule names the program, so this one does, and lets nothing new in.
pub const VIEWER_RULE_NAME: &str = "pace-viewer: nothing comes in unasked";

/// The roster's rules, and the program beside this one each is for.
const ROSTER_RULES: [(&str, &str); 3] = [
    (
        "pace-host: your devices asking for the roster",
        "pace-host.exe",
    ),
    (
        "pace-remote: your devices asking for the roster",
        "pace-remote.exe",
    ),
    ("pace: your devices asking for the roster", "pace.exe"),
];

/// How many of [`OUR_RULES`] a plain `--add` writes again; the rest are the
/// ways', which only their own flags change.
const ADD_WRITES: usize = 8;

/// Every rule this program writes.
const OUR_RULES: [&str; 12] = [
    RULE_NAME,
    SSH_RULE_NAME,
    GUEST_RULE_NAME,
    GUEST_ELSEWHERE_RULE_NAME,
    ROSTER_RULES[0].0,
    ROSTER_RULES[1].0,
    ROSTER_RULES[2].0,
    VIEWER_RULE_NAME,
    LAN_RULE_NAME,
    LAN_SSH_RULE_NAME,
    OPEN_RULE_NAME,
    OPEN_SSH_RULE_NAME,
];

/// Windows' word for the subnets this PC is on.
const LOCAL_SUBNET: &str = "LocalSubnet";

/// The ways in beside the tailnet that a rule can be for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ways {
    pub lan: bool,
    pub open: bool,
}

impl Ways {
    /// The ways the host's settings turn on.
    pub fn of(settings: &Resolved) -> Self {
        Self {
            lan: settings.bool("local-network"),
            open: settings.bool("open-to-internet"),
        }
    }

    /// The way that needs rules: open listens on every address, in place
    /// of the local network's listeners.
    pub fn door(self) -> Option<Door> {
        if self.open {
            Some(Door::Internet)
        } else if self.lan {
            Some(Door::Lan)
        } else {
            None
        }
    }

    /// Whether an allow rule from `remote` lets in no more than these ways
    /// and the tailnet do.
    pub fn within(self, remote: &str) -> bool {
        self.open
            || tailnet_only(remote)
            || (self.lan
                && remote
                    .split(',')
                    .map(str::trim)
                    .all(|part| part.eq_ignore_ascii_case(LOCAL_SUBNET) || tailnet_only(part)))
    }
}

/// A way in beside the tailnet, as the firewall sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Lan,
    Internet,
}

impl Door {
    fn of(way: Way) -> Option<Self> {
        match way {
            Way::Lan => Some(Self::Lan),
            Way::Open => Some(Self::Internet),
            _ => None,
        }
    }

    fn rule_name(self, proto: Proto) -> &'static str {
        match (self, proto) {
            (Self::Lan, Proto::Udp) => LAN_RULE_NAME,
            (Self::Lan, Proto::Tcp) => LAN_SSH_RULE_NAME,
            (Self::Internet, Proto::Udp) => OPEN_RULE_NAME,
            (Self::Internet, Proto::Tcp) => OPEN_SSH_RULE_NAME,
        }
    }

    fn addresses(self) -> &'static str {
        match self {
            Self::Lan => LOCAL_SUBNET,
            Self::Internet => "*",
        }
    }

    /// Where its callers are, as a sentence ends it.
    fn callers(self) -> &'static str {
        match self {
            Self::Lan => "your local network",
            Self::Internet => "any address",
        }
    }

    fn flag(self) -> &'static str {
        match self {
            Self::Lan => "--local-network",
            Self::Internet => "--open-to-internet",
        }
    }

    /// Whether a rule from `remote` lets this way's callers in. `address`
    /// is this PC's own on the local network: a hand-made rule for its
    /// subnet, written as numbers, holds it.
    fn admitted_by(self, remote: &str, address: Option<IpAddr>) -> bool {
        let remote = remote.trim();
        if remote.is_empty() || remote == "*" {
            return true;
        }
        self == Self::Lan
            && (remote
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(LOCAL_SUBNET))
                || address.is_some_and(|a| {
                    !a.is_unspecified() && !a.is_loopback() && address_list_has(remote, a)
                }))
    }
}

/// The traffic a rule is for: the stream, or SSH.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Proto {
    Udp,
    Tcp,
}

impl Proto {
    fn rule_name(self) -> &'static str {
        match self {
            Proto::Udp => RULE_NAME,
            Proto::Tcp => SSH_RULE_NAME,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Proto::Udp => "UDP",
            Proto::Tcp => "TCP",
        }
    }

    /// The firewall's number for it.
    fn number(self) -> i32 {
        match self {
            Proto::Udp => NET_FW_IP_PROTOCOL_UDP.0,
            Proto::Tcp => NET_FW_IP_PROTOCOL_TCP.0,
        }
    }

    /// Whether a rule for `protocol` (256 is any) covers this.
    fn covered_by(self, protocol: i32) -> bool {
        protocol == self.number() || protocol == 256
    }
}

/// Tailscale's addresses: its IPv4 range (the shared address space of RFC
/// 6598) and its IPv6 prefix.
pub const TAILNET_ADDRESSES: &str = "100.64.0.0/10,fd7a:115c:a1e0::/48";

/// One inbound firewall rule, as far as it matters here.
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    pub allow: bool,
    /// The firewall's protocol number; 256 is any.
    pub protocol: i32,
    pub program: String,
    pub service: String,
    pub ports: String,
    pub local: String,
    pub remote: String,
    /// Network profiles the rule applies in, as a mask.
    pub profiles: i32,
    /// Limited to an app package, a user or authenticated peers, which
    /// leaves a desktop program's traffic out.
    pub limited: bool,
}

impl Rule {
    /// What keeps this rule from doing its job for `program`, if anything.
    pub fn problems(&self, program: &Path, proto: Proto) -> Vec<String> {
        let mut found = self.basic_problems(program, proto);
        if !tailnet_only(&self.remote) {
            found.push(format!(
                "it lets in more than the tailnet (remote addresses {})",
                self.remote
            ));
        }
        found
    }

    /// What keeps any rule of ours from working, wherever it admits.
    fn basic_problems(&self, program: &Path, proto: Proto) -> Vec<String> {
        let mut found = vec![];
        if !self.enabled {
            found.push("it is turned off".to_owned());
        }
        if !self.allow {
            found.push("it blocks instead of allowing".to_owned());
        }
        if !proto.covered_by(self.protocol) {
            found.push(format!("it is not for {}", proto.label()));
        }
        if !same_program(&self.program, program) {
            found.push(format!("it is for {}", self.program));
        }
        found
    }
}

/// What the firewall does to the host's traffic.
pub struct Status {
    /// The traffic this is about.
    pub proto: Proto,
    /// The network profiles in use whose firewall is on (Domain, Private,
    /// Public).
    pub active: Vec<&'static str>,
    /// The rule `--add` writes for this traffic, if it is there.
    pub rule: Option<Rule>,
    /// Local Network's rule for this traffic, if it is there.
    pub lan_rule: Option<Rule>,
    /// Open to the Internet's rule for this traffic, if it is there.
    pub open_rule: Option<Rule>,
    /// The address the check is about.
    pub address: Option<IpAddr>,
    /// Other enabled inbound rules for this program: those its first-run
    /// prompt leaves, or ones made by hand.
    pub others: Vec<Rule>,
    /// Enabled rules for every program that let this traffic in to the host's
    /// address and port in a profile in use, such as Tailscale's own.
    pub general: Vec<Rule>,
}

impl Status {
    /// Why traffic arriving by `way` will not get through, if it will not.
    pub fn closed_because(&self, program: &Path, port: u16, way: Way) -> Option<String> {
        if self.active.is_empty() {
            return None;
        }
        if let Some(block) = self.others.iter().find(|r| !r.allow) {
            return Some(format!(
                "the rule \"{}\" blocks this program, and a block wins over an allow",
                block.name
            ));
        }
        if let Some(door) = Door::of(way) {
            return self.door_closed(program, port, door);
        }
        if !self.general.is_empty() {
            return None;
        }
        let name = self.proto.rule_name();
        match &self.rule {
            None => Some(format!(
                "no rule lets {} port {port} in",
                self.proto.label()
            )),
            Some(rule) => {
                let problems = rule.problems(program, self.proto);
                if !problems.is_empty() {
                    Some(format!(
                        "the rule \"{name}\" is wrong: {}",
                        problems.join("; ")
                    ))
                } else if !port_list_has(&rule.ports, port) {
                    Some(format!(
                        "the rule \"{name}\" is for port {}, not {port}",
                        rule.ports
                    ))
                } else {
                    None
                }
            }
        }
    }
}

impl Status {
    /// Why a caller by `door` is kept out: its own rule is missing or
    /// wrong, and no rule made by hand lets it in instead.
    fn door_closed(&self, program: &Path, port: u16, door: Door) -> Option<String> {
        let rule = match door {
            Door::Lan => &self.lan_rule,
            Door::Internet => &self.open_rule,
        };
        let name = door.rule_name(self.proto);
        let wrong = rule.as_ref().and_then(|rule| {
            let mut problems = rule.basic_problems(program, self.proto);
            if !rule.remote.trim().eq_ignore_ascii_case(door.addresses()) {
                problems.push(format!("it admits {}, not {}", rule.remote, door.callers()));
            }
            if !port_list_has(&rule.ports, port) {
                problems.push(format!("it is for port {}, not {port}", rule.ports));
            }
            Some(problems).filter(|p| !p.is_empty())
        });
        if rule.is_some() && wrong.is_none() {
            return None;
        }
        // A rule made by hand that does the same job is left alone.
        let by_hand = self.others.iter().chain(&self.general).any(|r| {
            r.allow
                && !r.limited
                && self.proto.covered_by(r.protocol)
                && port_list_has(&r.ports, port)
                && door.admitted_by(&r.remote, self.address)
        });
        if by_hand {
            return None;
        }
        Some(match wrong {
            Some(problems) => format!("the rule \"{name}\" is wrong: {}", problems.join("; ")),
            None => format!(
                "no rule lets {} port {port} in from {}",
                self.proto.label(),
                door.callers()
            ),
        })
    }
}

/// The command that writes `door`'s rules, as a person types it.
pub fn door_command(door: Door) -> String {
    format!("pace share firewall --add {}", door.flag())
}

/// Whether Windows Firewall would keep out a caller by the way in the
/// settings turn on. If it cannot be read, nothing is claimed about it.
pub fn switch_needs_rule(settings: &Resolved) -> bool {
    let Some(door) = Ways::of(settings).door() else {
        return false;
    };
    let Ok(program) = std::env::current_exe() else {
        return false;
    };
    let way = match door {
        Door::Lan => Way::Lan,
        Door::Internet => Way::Open,
    };
    let address = pace_network::reach::lan_addresses()
        .first()
        .map(|ip| IpAddr::V4(*ip));
    let port = settings.number("port") as u16;
    let ssh = settings
        .bool("ssh")
        .then(|| settings.number("ssh-port") as u16);
    [(Proto::Udp, Some(port)), (Proto::Tcp, ssh)]
        .into_iter()
        .filter_map(|(proto, port)| Some((proto, port?)))
        .any(|(proto, port)| {
            status(&program, port, address, proto)
                .is_ok_and(|s| s.closed_because(&program, port, way).is_some())
        })
}

/// A way's rules, left behind after its switch went off.
pub fn stale_doors(ways: Ways) -> Vec<Door> {
    let read = || -> anyhow::Result<Vec<Door>> {
        let _com = Com::init()?;
        let rules = rules()?;
        let mut stale = vec![];
        for (door, on) in [(Door::Lan, ways.lan), (Door::Internet, ways.open)] {
            let there = [Proto::Udp, Proto::Tcp].into_iter().any(|proto| {
                // SAFETY: COM is initialized above; a missing rule is an
                // error, which means it is not there.
                unsafe { rules.Item(&BSTR::from(door.rule_name(proto))) }.is_ok()
            });
            if there && !on {
                stale.push(door);
            }
        }
        Ok(stale)
    };
    read().unwrap_or_default()
}

/// After a way's switch changed outside the app: an administrator's
/// prompt puts the firewall in line at once, and any other is told how.
pub fn after_switch(settings: &Resolved) {
    let ways = Ways::of(settings);
    let needed = switch_needs_rule(settings).then(|| ways.door()).flatten();
    let stale = stale_doors(ways);
    if needed.is_none() && stale.is_empty() {
        return;
    }
    if !is_elevated() {
        if let Some(door) = needed {
            println!(
                "Windows Firewall will keep out devices from {}. In a command prompt run as \
                 administrator, run `{}`.",
                door.callers(),
                door_command(door)
            );
        }
        for door in stale {
            println!(
                "Windows Firewall still admits {}. In a command prompt run as administrator, \
                 run `pace share firewall --remove {}`.",
                door.callers(),
                door.flag()
            );
        }
        return;
    }
    let port = settings.number("port") as u16;
    let ssh = settings
        .bool("ssh")
        .then(|| settings.number("ssh-port") as u16);
    let guest = settings.number("guest-port") as u16;
    let flags = |door: Door| Ways {
        lan: door == Door::Lan,
        open: door == Door::Internet,
    };
    if let Some(door) = needed
        && let Err(e) = command(true, port, ssh, guest, false, flags(door))
    {
        println!("Couldn't change Windows Firewall: {e:#}");
    }
    for door in stale {
        if let Err(e) = command(false, port, ssh, guest, false, flags(door)) {
            println!("Couldn't change Windows Firewall: {e:#}");
        }
    }
}

/// `pace share firewall --add` or `--remove`. `ssh_port` (`--ssh`) adds
/// SSH's rule as well, and `guest_port` the guest port's; `elsewhere`
/// (`--guests-elsewhere`) adds the rule for guests on the internet.
/// `--remove` takes away all of them.
///
/// `ways` (`--local-network`, `--open-to-internet`) narrows it to those
/// ways' rules: added or removed, with the others left as they are.
pub fn command(
    add: bool,
    port: u16,
    ssh_port: Option<u16>,
    guest_port: u16,
    elsewhere: bool,
    ways: Ways,
) -> anyhow::Result<()> {
    if !is_elevated() {
        bail!(
            "changing Windows Firewall rules needs an administrator. Open a command prompt with \
             Run as administrator and run `pace share firewall --{}` there.",
            if add { "add" } else { "remove" }
        );
    }
    let program = std::env::current_exe().context("cannot find this program's path")?;
    let _com = Com::init()?;
    let rules = rules()?;
    let doors: Vec<Door> = [(Door::Lan, ways.lan), (Door::Internet, ways.open)]
        .into_iter()
        .filter_map(|(door, on)| on.then_some(door))
        .collect();
    if !doors.is_empty() {
        for door in &doors {
            for proto in [Proto::Udp, Proto::Tcp] {
                let name = door.rule_name(proto);
                if remove_named(&rules, name)? > 0 && !add {
                    println!("removed the rule \"{name}\"");
                }
            }
        }
        if !add {
            return Ok(());
        }
        // A block beats any allow rule, this one included.
        for block in scan(&rules, &program, None)?.0.iter().filter(|r| !r.allow) {
            remove_named(&rules, &block.name)?;
            println!(
                "removed the rule \"{}\", which blocked this program",
                block.name
            );
        }
        for door in doors {
            add_door_rule(&rules, &program, door, Proto::Udp, port)?;
            if let Some(ssh_port) = ssh_port {
                add_door_rule(&rules, &program, door, Proto::Tcp, ssh_port)?;
            }
        }
        return Ok(());
    }
    let mut removed = 0;
    let names: &[&str] = if add {
        &OUR_RULES[..ADD_WRITES]
    } else {
        &OUR_RULES
    };
    for name in names {
        let n = remove_named(&rules, name)?;
        if n > 0 && !add {
            println!("removed the rule \"{name}\"");
        }
        removed += n;
    }
    if !add {
        if removed == 0 {
            println!("there was no rule named \"{RULE_NAME}\" or \"{SSH_RULE_NAME}\"");
        }
        return Ok(());
    }

    // The ways whose rules are in place, so a rule that does their job is
    // not taken for one that lets in too much.
    let in_place = Ways {
        // SAFETY: COM is initialized above; a missing rule is an error.
        lan: unsafe { rules.Item(&BSTR::from(LAN_RULE_NAME)) }.is_ok(),
        // SAFETY: as above.
        open: unsafe { rules.Item(&BSTR::from(OPEN_RULE_NAME)) }.is_ok(),
    };
    // The prompt's rules for this program: a block beats the new rule,
    // and an allow lets in more than the ways that are on.
    for other in scan(&rules, &program, None)?.0 {
        if other.allow && in_place.within(&other.remote) {
            continue;
        }
        remove_named(&rules, &other.name)?;
        println!(
            "removed the rule \"{}\", which {} this program from {}",
            other.name,
            if other.allow {
                "let anyone reach"
            } else {
                "blocked"
            },
            if other.remote == "*" {
                "any address"
            } else {
                &other.remote
            }
        );
    }

    add_rule(&rules, &program, Proto::Udp, port)?;
    if let Some(ssh_port) = ssh_port {
        add_rule(&rules, &program, Proto::Tcp, ssh_port)?;
    }
    add_guest_rule(&rules, &program, guest_port)?;
    if elsewhere {
        add_guest_elsewhere_rule(&rules, &program, guest_port)?;
    }
    add_roster_rules(&rules, &program)?;
    add_viewer_rule(&rules, &program)?;
    Ok(())
}

/// Names the viewer in a rule that blocks what nobody asked for, so that
/// its first session does not raise Windows' firewall prompt over the
/// picture. What it asked for still arrives: replies to a flow this program
/// opened are not new traffic.
fn add_viewer_rule(rules: &INetFwRules, program: &Path) -> anyhow::Result<()> {
    let viewer = program.with_file_name("pace-viewer.exe");
    if !viewer.exists() {
        return Ok(());
    }
    // SAFETY: COM is initialized on this thread (by the caller); every
    // call below is on interfaces created here, with owned BSTR arguments.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a firewall rule")?;
        rule.SetName(&BSTR::from(VIEWER_RULE_NAME))?;
        rule.SetDescription(&BSTR::from(
            "The viewer only opens connections of its own, so nothing is let in to it. Added by \
             `pace share firewall --add`; removed by `pace share firewall --remove`.",
        ))?;
        rule.SetApplicationName(&BSTR::from(viewer.to_string_lossy().as_ref()))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_BLOCK)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules
            .Add(&rule)
            .context("Windows Firewall refused the rule")?;
    }
    println!("added the rule \"{VIEWER_RULE_NAME}\": nothing new comes in to pace-viewer");
    Ok(())
}

/// Writes the roster's rule for each program beside `program` that can
/// answer, and takes away a block the first-run prompt left on one, which
/// would beat it. An allow that prompt left is that program's own business.
fn add_roster_rules(rules: &INetFwRules, program: &Path) -> anyhow::Result<()> {
    let port = pace_network::door::PORT;
    for (name, file) in ROSTER_RULES {
        let answering = program.with_file_name(file);
        if !answering.exists() {
            continue;
        }
        for block in scan(rules, &answering, None)?.0.iter().filter(|r| {
            !r.allow && Proto::Udp.covered_by(r.protocol) && port_list_has(&r.ports, port)
        }) {
            remove_named(rules, &block.name)?;
            println!("removed the rule \"{}\", which blocked {file}", block.name);
        }
        // SAFETY: COM is initialized on this thread (by the caller); every
        // call below is on interfaces created here, with owned BSTR
        // arguments.
        unsafe {
            let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
                .context("cannot create a firewall rule")?;
            rule.SetName(&BSTR::from(name))?;
            rule.SetDescription(&BSTR::from(
                "Lets a device of your fleet ask this admin device for the fleet's roster, from \
                 your tailnet or your local network. It is given only to a key the roster \
                 admits. Added by `pace share firewall --add`; removed by `pace share firewall \
                 --remove`.",
            ))?;
            rule.SetApplicationName(&BSTR::from(answering.to_string_lossy().as_ref()))?;
            rule.SetProtocol(Proto::Udp.number())?;
            rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
            rule.SetRemoteAddresses(&BSTR::from(GUEST_ADDRESSES))?;
            rule.SetDirection(NET_FW_RULE_DIR_IN)?;
            rule.SetAction(NET_FW_ACTION_ALLOW)?;
            rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
            rule.SetEnabled(VARIANT_TRUE)?;
            rules
                .Add(&rule)
                .context("Windows Firewall refused the rule")?;
        }
        println!(
            "added the rule \"{name}\": UDP port {port} to {file} from {GUEST_ADDRESSES} only"
        );
    }
    Ok(())
}

/// Why a device asking this admin device for the roster at `port` would be
/// kept out, if it would. If the firewall cannot be read, nothing is claimed.
pub fn roster_closed(port: u16) -> Option<String> {
    let program = std::env::current_exe().ok()?;
    let check = || -> anyhow::Result<Option<String>> {
        let _com = Com::init()?;
        let rules = rules()?;
        for (name, file) in ROSTER_RULES {
            let answering = program.with_file_name(file);
            if !answering.exists() {
                continue;
            }
            // SAFETY: COM is initialized above; a missing rule is an error.
            let Ok(rule) = (unsafe { rules.Item(&BSTR::from(name)) }) else {
                return Ok(Some(format!("no rule lets UDP port {port} in to {file}")));
            };
            let rule = read_rule(&rule)?;
            let mut problems = rule.basic_problems(&answering, Proto::Udp);
            if !port_list_has(&rule.ports, port) {
                problems.push(format!("it is for port {}, not {port}", rule.ports));
            }
            if !problems.is_empty() {
                return Ok(Some(format!(
                    "the rule \"{name}\" is wrong: {}",
                    problems.join("; ")
                )));
            }
        }
        Ok(None)
    };
    check().unwrap_or_else(|e| {
        tracing::debug!("cannot check Windows Firewall: {e:#}");
        None
    })
}

/// Writes one of a way's two rules: this program, on `port`, from the
/// way's addresses. The address list is what limits it, in every network
/// profile: Windows calls a home network Public until told otherwise.
fn add_door_rule(
    rules: &INetFwRules,
    program: &Path,
    door: Door,
    proto: Proto,
    port: u16,
) -> anyhow::Result<()> {
    let name = door.rule_name(proto);
    // SAFETY: COM is initialized on this thread (by the caller); every
    // call below is on interfaces created here, with owned BSTR arguments.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a firewall rule")?;
        rule.SetName(&BSTR::from(name))?;
        rule.SetDescription(&BSTR::from(format!(
            "Lets your fleet's devices reach this computer's pace-host from {}; only a device \
             the fleet lists gets in. Added when the switch for this way is turned on, or by \
             `{}`; removed when it is turned off.",
            door.callers(),
            door_command(door)
        )))?;
        rule.SetApplicationName(&BSTR::from(program.to_string_lossy().as_ref()))?;
        // The protocol comes before the port: a port needs one.
        rule.SetProtocol(proto.number())?;
        rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
        rule.SetRemoteAddresses(&BSTR::from(door.addresses()))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules
            .Add(&rule)
            .context("Windows Firewall refused the rule")?;
    }
    println!(
        "added the rule \"{name}\": {} port {port} to {} from {}",
        proto.label(),
        program.display(),
        door.callers()
    );
    Ok(())
}

/// Writes the rule for guests elsewhere: UDP to this program on the guest
/// port, from any address. The host listens there only while an invite
/// lives, and hears a caller from beyond the local network only while the
/// router holds the port for an invite to someone elsewhere.
fn add_guest_elsewhere_rule(rules: &INetFwRules, program: &Path, port: u16) -> anyhow::Result<()> {
    // SAFETY: COM is initialized on this thread (by the caller); every
    // call below is on interfaces created here, with owned BSTR arguments.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a firewall rule")?;
        rule.SetName(&BSTR::from(GUEST_ELSEWHERE_RULE_NAME))?;
        rule.SetDescription(&BSTR::from(
            "Lets a guest you invited from elsewhere on the internet reach this computer's \
             pace-host, on the port that is open only while an invite lives. Added by `pace \
             share firewall --add --guests-elsewhere`; removed by `pace share firewall \
             --remove`.",
        ))?;
        rule.SetApplicationName(&BSTR::from(program.to_string_lossy().as_ref()))?;
        rule.SetProtocol(Proto::Udp.number())?;
        rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
        rule.SetRemoteAddresses(&BSTR::from("*"))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules
            .Add(&rule)
            .context("Windows Firewall refused the rule")?;
    }
    println!(
        "added the rule \"{GUEST_ELSEWHERE_RULE_NAME}\": UDP port {port} to {} from any address",
        program.display()
    );
    Ok(())
}

/// Whether Windows Firewall lets a caller from the internet reach the
/// guest port: it is off for the networks in use, or our rule is there. If
/// it cannot be read, nothing is claimed about it.
pub fn allows_elsewhere(port: u16) -> bool {
    let Ok(program) = std::env::current_exe() else {
        return true;
    };
    let check = || -> anyhow::Result<bool> {
        let _com = Com::init()?;
        let policy = policy()?;
        // SAFETY: COM is initialized on this thread; plain property reads.
        let on = unsafe {
            let current = policy.CurrentProfileTypes()?;
            let mut on = false;
            for profile in [
                NET_FW_PROFILE2_DOMAIN,
                NET_FW_PROFILE2_PRIVATE,
                NET_FW_PROFILE2_PUBLIC,
            ] {
                on |= current & profile.0 != 0
                    && policy
                        .get_FirewallEnabled(NET_FW_PROFILE_TYPE2(profile.0))?
                        .as_bool();
            }
            on
        };
        if !on {
            return Ok(true);
        }
        // SAFETY: as above; a missing rule is an error, which means none.
        let rules = unsafe { policy.Rules() }.context("cannot read the firewall's rules")?;
        let Ok(rule) = (unsafe { rules.Item(&BSTR::from(GUEST_ELSEWHERE_RULE_NAME)) }) else {
            return Ok(false);
        };
        let rule = read_rule(&rule)?;
        Ok(rule.enabled
            && rule.allow
            && Proto::Udp.covered_by(rule.protocol)
            && same_program(&rule.program, &program)
            && port_list_has(&rule.ports, port)
            && rule.remote == "*")
    };
    check().unwrap_or_else(|e| {
        tracing::debug!("cannot check Windows Firewall: {e:#}");
        true
    })
}

/// Writes the guest port's rule: UDP to this program on the port guests
/// are heard on, from the tailnet and this computer's local networks. The
/// host listens there only while it holds an invite, and what answers
/// asks for the invite's secret.
fn add_guest_rule(rules: &INetFwRules, program: &Path, port: u16) -> anyhow::Result<()> {
    // SAFETY: COM is initialized on this thread (by the caller); every
    // call below is on interfaces created here, with owned BSTR arguments.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a firewall rule")?;
        rule.SetName(&BSTR::from(GUEST_RULE_NAME))?;
        rule.SetDescription(&BSTR::from(
            "Lets a guest you invited reach this computer's pace-host from your tailnet or \
             your local network, on the port that is open only while an invite lives. Added \
             by `pace share firewall --add`; removed by `pace share firewall --remove`.",
        ))?;
        rule.SetApplicationName(&BSTR::from(program.to_string_lossy().as_ref()))?;
        rule.SetProtocol(Proto::Udp.number())?;
        rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
        rule.SetRemoteAddresses(&BSTR::from(GUEST_ADDRESSES))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules
            .Add(&rule)
            .context("Windows Firewall refused the rule")?;
    }
    println!(
        "added the rule \"{GUEST_RULE_NAME}\": UDP port {port} to {} from {GUEST_ADDRESSES} only",
        program.display()
    );
    Ok(())
}

/// Writes one of the two rules.
fn add_rule(rules: &INetFwRules, program: &Path, proto: Proto, port: u16) -> anyhow::Result<()> {
    let name = proto.rule_name();
    let what = match proto {
        Proto::Udp => "viewers",
        Proto::Tcp => "SSH clients",
    };
    // SAFETY: COM is initialized on this thread (by the caller); every
    // call below is on interfaces created here, with owned BSTR arguments.
    unsafe {
        let rule: INetFwRule = CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER)
            .context("cannot create a firewall rule")?;
        rule.SetName(&BSTR::from(name))?;
        rule.SetDescription(&BSTR::from(format!(
            "Lets {what} on your tailnet reach this computer's pace-host, and no one else. \
             Added by `pace share firewall --add`; removed by `pace share firewall \
             --remove`."
        )))?;
        rule.SetApplicationName(&BSTR::from(program.to_string_lossy().as_ref()))?;
        // The protocol comes before the port: a port needs one.
        rule.SetProtocol(proto.number())?;
        rule.SetLocalPorts(&BSTR::from(port.to_string()))?;
        rule.SetRemoteAddresses(&BSTR::from(TAILNET_ADDRESSES))?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        // The tailnet's interface can be in any profile; the addresses are
        // what limit the rule.
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules
            .Add(&rule)
            .context("Windows Firewall refused the rule")?;
    }
    println!(
        "added the rule \"{name}\": {} port {port} to {} from {TAILNET_ADDRESSES} only",
        proto.label(),
        program.display()
    );
    Ok(())
}

/// Reads what the firewall does to `proto` traffic for `program` on `port`
/// at `address` (the host's tailnet address, when known).
pub fn status(
    program: &Path,
    port: u16,
    address: Option<IpAddr>,
    proto: Proto,
) -> anyhow::Result<Status> {
    let _com = Com::init()?;
    let policy = policy()?;
    // SAFETY: COM is initialized on this thread; plain property reads.
    let (active, current) = unsafe {
        let current = policy.CurrentProfileTypes()?;
        let mut active = vec![];
        for (profile, name) in [
            (NET_FW_PROFILE2_DOMAIN, "Domain"),
            (NET_FW_PROFILE2_PRIVATE, "Private"),
            (NET_FW_PROFILE2_PUBLIC, "Public"),
        ] {
            if current & profile.0 != 0
                && policy
                    .get_FirewallEnabled(NET_FW_PROFILE_TYPE2(profile.0))?
                    .as_bool()
            {
                active.push(name);
            }
        }
        (active, current)
    };
    // SAFETY: as above.
    let rules = unsafe { policy.Rules() }.context("cannot read the firewall's rules")?;
    // SAFETY: as above; a missing rule is an error, which means none.
    let rule = unsafe { rules.Item(&BSTR::from(proto.rule_name())) }
        .ok()
        .map(|r| read_rule(&r))
        .transpose()?;
    let named = |name: &str| -> anyhow::Result<Option<Rule>> {
        // SAFETY: as above; a missing rule is an error, which means none.
        unsafe { rules.Item(&BSTR::from(name)) }
            .ok()
            .map(|r| read_rule(&r))
            .transpose()
    };
    let lan_rule = named(Door::Lan.rule_name(proto))?;
    let open_rule = named(Door::Internet.rule_name(proto))?;
    let (others, general) = scan(&rules, program, address.map(|a| (a, port, proto)))?;
    let mut general: Vec<Rule> = general
        .into_iter()
        .filter(|r| r.profiles & current != 0)
        .collect();
    // Tailscale's own first, as the one worth naming.
    general.sort_by_key(|r| !r.name.starts_with("Tailscale"));
    Ok(Status {
        proto,
        active,
        rule,
        lan_rule,
        open_rule,
        address,
        others,
        general,
    })
}

/// Warns when the firewall will keep out viewers (UDP) or SSH clients (TCP)
/// arriving by `way`, so a host that cannot be reached says why instead of
/// only timing out on the other side.
pub fn warn_if_closed(address: std::net::SocketAddr, proto: Proto, way: Way) {
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let port = address.port();
    // Every address has no one address to ask about: the local network's
    // first stands for it.
    let about = if address.ip().is_unspecified() {
        pace_network::reach::lan_addresses()
            .first()
            .map(|ip| IpAddr::V4(*ip))
    } else {
        Some(address.ip())
    };
    let status = match status(&program, port, about, proto) {
        Ok(status) => status,
        Err(e) => {
            tracing::debug!("cannot check Windows Firewall: {e:#}");
            return;
        }
    };
    if let Some(why) = status.closed_because(&program, port, way) {
        let whose = match proto {
            Proto::Udp => "viewers'",
            Proto::Tcp => "SSH",
        };
        let command = match Door::of(way) {
            Some(door) => door_command(door),
            None => {
                let flags = match proto {
                    Proto::Udp if port == pace_protocol::DEFAULT_PORT => String::new(),
                    Proto::Udp => format!(" --port {port}"),
                    Proto::Tcp if port == pace_ssh::DEFAULT_PORT => " --ssh".to_owned(),
                    Proto::Tcp => format!(" --ssh --ssh-port {port}"),
                };
                format!("pace share firewall --add{flags}")
            }
        };
        tracing::warn!(
            "Windows Firewall will drop {whose} traffic: {why}. In a command prompt run as \
             administrator, run `{command}`"
        );
    }
}

/// Warns when the guest port's own rule is not there to let an invited
/// guest in.
pub fn warn_guest_if_closed(address: std::net::SocketAddr) {
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    let port = address.port();
    let check = || -> anyhow::Result<Option<String>> {
        let _com = Com::init()?;
        let policy = policy()?;
        // SAFETY: COM is initialized on this thread; plain property reads.
        let on = unsafe {
            let current = policy.CurrentProfileTypes()?;
            let mut on = false;
            for profile in [
                NET_FW_PROFILE2_DOMAIN,
                NET_FW_PROFILE2_PRIVATE,
                NET_FW_PROFILE2_PUBLIC,
            ] {
                on |= current & profile.0 != 0
                    && policy
                        .get_FirewallEnabled(NET_FW_PROFILE_TYPE2(profile.0))?
                        .as_bool();
            }
            on
        };
        if !on {
            return Ok(None);
        }
        // SAFETY: as above; a missing rule is an error, which means none.
        let rules = unsafe { policy.Rules() }.context("cannot read the firewall's rules")?;
        let Ok(rule) = (unsafe { rules.Item(&BSTR::from(GUEST_RULE_NAME)) }) else {
            return Ok(Some(format!("no rule lets UDP port {port} in")));
        };
        let rule = read_rule(&rule)?;
        let problems = rule.basic_problems(&program, Proto::Udp);
        Ok(if !problems.is_empty() {
            Some(format!(
                "the rule \"{GUEST_RULE_NAME}\" is wrong: {}",
                problems.join("; ")
            ))
        } else if !port_list_has(&rule.ports, port) {
            Some(format!(
                "the rule \"{GUEST_RULE_NAME}\" is for port {}, not {port}",
                rule.ports
            ))
        } else {
            None
        })
    };
    match check() {
        Ok(Some(why)) => tracing::warn!(
            "Windows Firewall will drop guests' traffic: {why}. In a command prompt run as \
             administrator, run `pace share firewall --add`"
        ),
        Ok(None) => {}
        Err(e) => tracing::debug!("cannot check Windows Firewall: {e:#}"),
    }
}

/// Whether two program paths name the same file, as Windows compares them.
fn same_program(rule: &str, program: &Path) -> bool {
    rule.eq_ignore_ascii_case(&program.to_string_lossy())
}

/// COM, initialized for this thread for as long as this lives.
struct Com {
    owned: bool,
}

impl Com {
    fn init() -> anyhow::Result<Self> {
        // SAFETY: no reserved pointer; balanced by CoUninitialize on drop
        // when it succeeded.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            // Already initialized another way on this thread; usable as is.
            return Ok(Self { owned: false });
        }
        hr.ok().context("cannot start COM")?;
        Ok(Self { owned: true })
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: balances the successful CoInitializeEx above, on the
            // same thread (the guard is not Send).
            unsafe { CoUninitialize() };
        }
    }
}

fn policy() -> anyhow::Result<INetFwPolicy2> {
    // SAFETY: COM is initialized by the caller.
    unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
        .context("cannot reach Windows Firewall (is its service running?)")
}

fn rules() -> anyhow::Result<INetFwRules> {
    // SAFETY: COM is initialized by the caller.
    unsafe { policy()?.Rules() }.context("cannot read the firewall's rules")
}

/// Removes every rule called `name`. Returns how many there were.
fn remove_named(rules: &INetFwRules, name: &str) -> anyhow::Result<usize> {
    let name = BSTR::from(name);
    let mut removed = 0;
    // Remove takes one rule at a time; a few names repeat.
    // SAFETY: COM is initialized by the caller; plain calls with an owned
    // BSTR.
    while unsafe { rules.Item(&name) }.is_ok() && removed < 64 {
        unsafe { rules.Remove(&name) }
            .with_context(|| format!("cannot remove the firewall rule \"{name}\""))?;
        removed += 1;
    }
    Ok(removed)
}

fn read_rule(rule: &INetFwRule) -> anyhow::Result<Rule> {
    // An empty text property can come back as an error; it means "any".
    let text = |r: windows::core::Result<BSTR>| r.map(|b| b.to_string()).unwrap_or_default();
    // SAFETY: COM is initialized by the caller; plain property reads.
    unsafe {
        Ok(Rule {
            name: rule.Name()?.to_string(),
            enabled: rule.Enabled()?.as_bool(),
            allow: rule.Action()? == NET_FW_ACTION_ALLOW,
            protocol: rule.Protocol()?,
            program: text(rule.ApplicationName()),
            service: text(rule.ServiceName()),
            ports: text(rule.LocalPorts()),
            local: text(rule.LocalAddresses()),
            remote: text(rule.RemoteAddresses()),
            profiles: rule.Profiles()?,
            limited: match rule.cast::<INetFwRule3>() {
                Ok(r3) => {
                    [
                        r3.LocalAppPackageId(),
                        r3.LocalUserOwner(),
                        r3.LocalUserAuthorizedList(),
                        r3.RemoteUserAuthorizedList(),
                        r3.RemoteMachineAuthorizedList(),
                    ]
                    .into_iter()
                    .any(|t| !text(t).is_empty())
                        || r3.SecureFlags().unwrap_or(0) != 0
                }
                Err(_) => false,
            },
        })
    }
}

/// Every enabled inbound rule but ours, sorted into those for `program`
/// and, given the host's address, port and protocol, those for every
/// program that let that traffic in there.
fn scan(
    rules: &INetFwRules,
    program: &Path,
    target: Option<(IpAddr, u16, Proto)>,
) -> anyhow::Result<(Vec<Rule>, Vec<Rule>)> {
    let (mut mine, mut general) = (vec![], vec![]);
    // SAFETY: COM is initialized by the caller. The enumerator hands out
    // VARIANTs it owns no longer; each is cleared after use, which
    // releases the rule it holds.
    unsafe {
        let all: IEnumVARIANT = rules._NewEnum()?.cast()?;
        loop {
            let mut item = [VARIANT::default()];
            let mut fetched = 0;
            if all.Next(&mut item, &mut fetched).is_err() || fetched == 0 {
                break;
            }
            let held = &item[0].Anonymous.Anonymous;
            let dispatch: Option<IDispatch> = if held.vt == VT_DISPATCH {
                (*held.Anonymous.pdispVal).clone()
            } else {
                None
            };
            let _ = VariantClear(&mut item[0]);
            let Some(rule) = dispatch.and_then(|d| d.cast::<INetFwRule>().ok()) else {
                continue;
            };
            if rule.Direction().ok() != Some(NET_FW_RULE_DIR_IN) {
                continue;
            }
            let Ok(read) = read_rule(&rule) else {
                continue;
            };
            // Our own rules, the guests' and the ways' included: those are
            // meant to let in more than the tailnet.
            if OUR_RULES.contains(&read.name.as_str()) || !read.enabled {
                continue;
            }
            let any = |s: &str| s.is_empty() || s == "*";
            if same_program(&read.program, program) {
                mine.push(read);
            } else if let Some((address, port, proto)) = target
                && any(&read.program)
                && any(&read.service)
                && read.allow
                && !read.limited
                && proto.covered_by(read.protocol)
                && port_list_has(&read.ports, port)
                && address_list_has(&read.local, address)
                && (any(&read.remote) || tailnet_only(&read.remote))
            {
                general.push(read);
            }
        }
    }
    Ok((mine, general))
}
