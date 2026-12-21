//! Whether this computer's Wi-Fi saves power, which `pace doctor` warns
//! of: between packets the radio sleeps, and what arrives for it waits at
//! the access point until it next wakes, tens of milliseconds later. Asked
//! of the kernel as `iw` does (nl80211, over generic netlink), which any
//! account may; nothing here changes it.

use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

/// Netlink's and nl80211's own numbers (`linux/genetlink.h`,
/// `linux/nl80211.h`), which never change.
const GENL_ID_CTRL: u16 = 0x10;
const CTRL_CMD_GETFAMILY: u8 = 3;
const CTRL_ATTR_FAMILY_ID: u16 = 1;
const CTRL_ATTR_FAMILY_NAME: u16 = 2;
const NL80211_CMD_GET_POWER_SAVE: u8 = 62;
const NL80211_ATTR_IFINDEX: u16 = 3;
const NL80211_ATTR_PS_STATE: u16 = 93;

/// A netlink message's header, and generic netlink's after it.
const HEADERS: usize = 16 + 4;

/// The Wi-Fi interfaces that are up, and whether each saves power. One
/// whose driver does not say is left out.
pub fn power_saving() -> Vec<(String, bool)> {
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    let up: Vec<(String, u32)> = entries
        .flatten()
        .filter(|e| e.path().join("phy80211").exists())
        .filter(|e| {
            std::fs::read_to_string(e.path().join("operstate")).is_ok_and(|s| s.trim() == "up")
        })
        .filter_map(|e| {
            let index = std::fs::read_to_string(e.path().join("ifindex")).ok()?;
            let name = e.file_name().into_string().ok()?;
            Some((name, index.trim().parse().ok()?))
        })
        .collect();
    if up.is_empty() {
        return Vec::new();
    }
    let Ok(wireless) = Wireless::open() else {
        return Vec::new();
    };
    up.into_iter()
        .filter_map(|(name, index)| Some((name, wireless.saves_power(index).ok()?)))
        .collect()
}

struct Wireless {
    socket: OwnedFd,
    family: u16,
}

impl Wireless {
    fn open() -> io::Result<Self> {
        // SAFETY: no pointers; the descriptor is checked and then owned.
        let socket = unsafe {
            let fd = libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                libc::NETLINK_GENERIC,
            );
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        let wait = libc::timeval {
            tv_sec: 1,
            tv_usec: 0,
        };
        // SAFETY: a live socket and a timeval with its size.
        unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const wait).cast(),
                size_of_val(&wait) as libc::socklen_t,
            );
        }
        let family = ask(
            &socket,
            GENL_ID_CTRL,
            CTRL_CMD_GETFAMILY,
            (CTRL_ATTR_FAMILY_NAME, b"nl80211\0"),
            CTRL_ATTR_FAMILY_ID,
        )?;
        let family = family
            .first_chunk()
            .map(|id| u16::from_ne_bytes(*id))
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(Self { socket, family })
    }

    fn saves_power(&self, interface: u32) -> io::Result<bool> {
        let state = ask(
            &self.socket,
            self.family,
            NL80211_CMD_GET_POWER_SAVE,
            (NL80211_ATTR_IFINDEX, &interface.to_ne_bytes()),
            NL80211_ATTR_PS_STATE,
        )?;
        Ok(state.iter().any(|b| *b != 0))
    }
}

/// Sends one command with one attribute, and returns the attribute
/// `wanted` of the answer.
fn ask(
    socket: &OwnedFd,
    family: u16,
    command: u8,
    (kind, value): (u16, &[u8]),
    wanted: u16,
) -> io::Result<Vec<u8>> {
    let attribute = 4 + value.len();
    let total = HEADERS + attribute.next_multiple_of(4);
    let mut message = Vec::with_capacity(total);
    message.extend((total as u32).to_ne_bytes());
    message.extend(family.to_ne_bytes());
    message.extend((libc::NLM_F_REQUEST as u16).to_ne_bytes());
    // Its number, and the sender's, which the kernel fills in.
    message.extend([0; 8]);
    message.extend([command, 1, 0, 0]);
    message.extend((attribute as u16).to_ne_bytes());
    message.extend(kind.to_ne_bytes());
    message.extend(value);
    message.resize(total, 0);
    let mut answer = [0u8; 8192];
    // SAFETY: both buffers are ours, passed with their lengths; a netlink
    // socket with no address set sends to the kernel.
    let got = unsafe {
        if libc::send(
            socket.as_raw_fd(),
            message.as_ptr().cast(),
            message.len(),
            0,
        ) < 0
        {
            return Err(io::Error::last_os_error());
        }
        libc::recv(
            socket.as_raw_fd(),
            answer.as_mut_ptr().cast(),
            answer.len(),
            0,
        )
    };
    if got < 0 {
        return Err(io::Error::last_os_error());
    }
    let answer = &answer[..got as usize];
    let u16_at = |at: usize| {
        let bytes = answer.get(at..at + 2)?;
        Some(u16::from_ne_bytes([bytes[0], bytes[1]]))
    };
    // A refusal comes as an error message, never the family's.
    if u16_at(4) != Some(family) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut at = HEADERS;
    while let (Some(len), Some(kind)) = (u16_at(at), u16_at(at + 2)) {
        let len = len as usize;
        if len < 4 {
            break;
        }
        if kind == wanted {
            return answer
                .get(at + 4..at + len)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| io::ErrorKind::InvalidData.into());
        }
        at += len.next_multiple_of(4);
    }
    Err(io::ErrorKind::NotFound.into())
}
