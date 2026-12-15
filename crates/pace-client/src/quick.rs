//! Quick open: what a home-screen or lock-screen widget and a shortcut
//! offer, and the links they open the app with. Each platform draws them;
//! the list, its words and the links are here, once.
//!
//! A link only ever names a computer or group of the device's own fleet.
//! It carries no address, so a link from anywhere can do no more than
//! open what the person could open from the Fleet page.

use crate::Device;

const SCHEME: &str = "paceremote://";
const OPEN: &str = "open/";
const CONNECT_ALL: &str = "connect-all/";

/// What a quick-open entry opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum QuickKind {
    /// One computer's screen.
    Computer,
    /// A group, with Connect All.
    Group,
}

/// One entry of a widget or a shortcut's list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickTarget {
    /// Whether it is a computer or a group.
    pub kind: QuickKind,
    /// The computer's or group's name.
    pub name: String,
    /// What it does, in the words a shortcut says: "Open studio",
    /// "Connect All Lab".
    pub title: String,
    /// The line under it: "Linux", "3 Computers".
    pub subtitle: String,
    /// The link that opens it in the app.
    pub link: String,
}

/// What a link asks the app to open.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct QuickLink {
    /// Whether it is a computer or a group.
    pub kind: QuickKind,
    /// The computer's or group's name.
    pub name: String,
}

fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn unescaped(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn system_name(os: &str) -> &str {
    match os {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        "freebsd" => "FreeBSD",
        "" => "Computer",
        other => other,
    }
}

/// What a quick-open link asks for; `None` for anything else.
#[uniffi::export]
pub fn quick_link(url: String) -> Option<QuickLink> {
    let rest = url.strip_prefix(SCHEME)?;
    let (kind, name) = if let Some(name) = rest.strip_prefix(OPEN) {
        (QuickKind::Computer, name)
    } else {
        (QuickKind::Group, rest.strip_prefix(CONNECT_ALL)?)
    };
    let name = unescaped(name)?;
    (!name.is_empty() && !name.contains('/')).then_some(QuickLink { kind, name })
}

/// What the app says when a widget or shortcut names something this
/// device's fleet no longer has.
#[uniffi::export]
pub fn quick_link_missing(link: QuickLink) -> String {
    match link.kind {
        QuickKind::Computer => format!("{} isn't in this device's fleet.", link.name),
        QuickKind::Group => format!("This device's fleet has no group called {}.", link.name),
    }
}

#[uniffi::export]
impl Device {
    /// What a widget or shortcut offers: the fleet's computers, then its
    /// groups that have any.
    pub fn quick_targets(&self) -> Vec<QuickTarget> {
        let mut out: Vec<QuickTarget> = self
            .host_entries()
            .into_iter()
            .map(|host| QuickTarget {
                kind: QuickKind::Computer,
                title: format!("Open {}", host.name),
                subtitle: system_name(&host.os).to_owned(),
                link: format!("{SCHEME}{OPEN}{}", escaped(&host.name)),
                name: host.name,
            })
            .collect();
        out.extend(
            self.fleet_groups()
                .into_iter()
                .filter(|group| !group.computers.is_empty())
                .map(|group| QuickTarget {
                    kind: QuickKind::Group,
                    title: format!("Connect All {}", group.name),
                    subtitle: match group.computers.len() {
                        1 => "1 Computer".to_owned(),
                        n => format!("{n} Computers"),
                    },
                    link: format!("{SCHEME}{CONNECT_ALL}{}", escaped(&group.name)),
                    name: group.name,
                }),
        );
        out
    }
}
