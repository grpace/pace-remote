//! Waking a sleeping computer: what a host says about how to wake it, and
//! the Wake-on-LAN packet another machine of its network sends for it.
//!
//! A sleeping computer is off the tailnet, so nothing reaches it through
//! Tailscale. Its network adapter, if set to, still listens for a "magic
//! packet": six bytes of 0xff, then its hardware address sixteen times,
//! sent as a broadcast on its own local network. So a host says, while it
//! is awake, which adapters it has, which local network each is on and
//! whether each wakes on such a packet ([`WakeFacts`]); it signs that with
//! its device key ([`WakeCard`], signed in `pace_network::wake`), and every
//! member keeps the newest copy, to hand to a machine awake on that network
//! when it has to be woken.

use serde::{Deserialize, Serialize};

/// What a host says about waking it: signed by its device key and carried
/// as the text of [`WakeCard::card`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeFacts {
    /// The host's device key fingerprint (`sha256:` and 64 hex digits): the
    /// key that signed this, and the one the roster lists for it.
    pub host: String,
    /// When the host read these facts, seconds since the Unix epoch. A
    /// member keeps the newest it has seen.
    pub made: u64,
    /// The operating system, as Rust names it: `linux`, `windows`, `macos`.
    pub os: String,
    /// Its network adapters that have a hardware address, Tailscale's and
    /// virtual ones left out.
    pub adapters: Vec<Adapter>,
    /// What kind of machine it is, from its firmware, so a device draws a
    /// laptop that is not named like one. Absent when it could not tell.
    #[serde(default, skip_serializing_if = "Chassis::is_unknown")]
    pub chassis: Chassis,
}

/// What kind of machine a host is ([`WakeFacts::chassis`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Chassis {
    Desktop,
    Laptop,
    Server,
    /// It could not tell, or a kind this reader does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

impl Chassis {
    /// Whether it could not tell (`skip_serializing_if`).
    pub fn is_unknown(&self) -> bool {
        *self == Self::Unknown
    }

    /// As the wire names it; empty when unknown.
    pub fn word(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Desktop => "desktop",
            Self::Laptop => "laptop",
            Self::Server => "server",
        }
    }

    /// From an SMBIOS chassis type, the number a PC's firmware reports.
    pub fn of_smbios(kind: u8) -> Self {
        match kind {
            8 | 9 | 10 | 11 | 14 | 30 | 31 | 32 => Self::Laptop,
            17 | 23 | 25 | 28 | 29 => Self::Server,
            3 | 4 | 5 | 6 | 7 | 13 | 15 | 16 | 24 | 34 | 35 | 36 => Self::Desktop,
            _ => Self::Unknown,
        }
    }
}

impl WakeFacts {
    /// The adapters a magic packet can wake: the setting is on, or could
    /// not be read (a packet costs nothing to try).
    pub fn wakeable(&self) -> impl Iterator<Item = &Adapter> {
        self.adapters
            .iter()
            .filter(|a| matches!(a.wake, WakeOn::On | WakeOn::Unknown) && a.hardware().is_some())
    }
}

/// One network adapter of a host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapter {
    /// The system's name for it: `enp5s0`, `Ethernet`, `en0`.
    pub name: String,
    /// Its hardware (MAC) address, as six hex pairs with colons.
    pub mac: String,
    pub kind: AdapterKind,
    /// The IPv4 network it is on, as `address/prefix` of the network
    /// (`192.168.1.0/24`). Absent when it has no IPv4 address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<String>,
    /// The network's broadcast address (`192.168.1.255`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broadcast: Option<String>,
    /// The hardware address of the network's gateway, when known: two
    /// networks with the same numbers in two different houses have
    /// different routers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
    /// Whether it wakes the machine on a magic packet.
    pub wake: WakeOn,
}

impl Adapter {
    /// Its hardware address as bytes, when it is a well-formed one.
    pub fn hardware(&self) -> Option<[u8; 6]> {
        parse_mac(&self.mac)
    }

    /// Whether this adapter and `other` are on the same local network: the
    /// same IPv4 network and, when both know it, the same gateway.
    pub fn shares_network(&self, other: &Adapter) -> bool {
        let (Some(a), Some(b)) = (&self.network, &other.network) else {
            return false;
        };
        if a != b {
            return false;
        }
        match (&self.gateway, &other.gateway) {
            (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
            _ => true,
        }
    }
}

/// What kind of adapter it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdapterKind {
    /// Ethernet: Wake-on-LAN's home.
    Wired,
    /// Wi-Fi: Wake-on-WLAN exists on few machines, and only while the
    /// adapter keeps its connection in sleep.
    Wireless,
    /// Anything else, or a kind this reader does not know.
    #[default]
    #[serde(other)]
    Other,
}

/// Whether an adapter wakes the machine on a magic packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WakeOn {
    On,
    /// It can, and is set not to.
    Off,
    /// The adapter cannot wake the machine at all.
    Unsupported,
    /// The setting could not be read without administrator rights, or a
    /// value this reader does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// A host's [`WakeFacts`], signed by its device key. The text is kept as it
/// was signed, as a roster is, so checking it never depends on how JSON is
/// written again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeCard {
    /// The [`WakeFacts`] document, as JSON text: the exact bytes signed.
    pub card: String,
    /// The signing key's SubjectPublicKeyInfo, DER: what its fingerprint
    /// is the hash of.
    #[serde(with = "crate::control::base64_bytes")]
    pub key: Vec<u8>,
    /// ECDSA P-256 with SHA-256 over the context `paceremote wake card
    /// v1\0` and the card's bytes, as r and s of 32 bytes each.
    #[serde(with = "crate::control::base64_bytes")]
    pub signature: Vec<u8>,
}

/// Where a host sent a magic packet, as it reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeSent {
    /// The hardware address in the packet.
    pub mac: String,
    /// Where it went, `address:port`.
    pub to: String,
    /// The sender's adapter it left by, when it chose one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// The UDP port magic packets go to. The adapter does not look at the port;
/// 9 (discard) is the custom.
pub const WAKE_PORT: u16 = 9;

/// The Wake-on-LAN magic packet for `mac`: six bytes of 0xff, then the
/// address sixteen times.
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0xffu8; 102];
    for chunk in packet[6..].as_chunks_mut::<6>().0 {
        chunk.copy_from_slice(&mac);
    }
    packet
}

/// `aa:bb:cc:dd:ee:ff` (or with dashes) as bytes. The all-zero address,
/// which virtual adapters show, is not one.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let mut parts = text.trim().split([':', '-']);
    for byte in &mut out {
        *byte = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    (parts.next().is_none() && out != [0; 6]).then_some(out)
}

/// Bytes as `aa:bb:cc:dd:ee:ff`.
pub fn format_mac(mac: [u8; 6]) -> String {
    mac.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}
