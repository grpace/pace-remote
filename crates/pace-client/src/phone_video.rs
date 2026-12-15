//! What the phones need to know about HEVC 4:4:4 and their built-in
//! Tailscale key, in one place for both apps; and the stream every viewer
//! decodes to learn whether its decoder takes an H.264 recovery frame.

use crate::{Device, runtime};
use std::sync::Arc;

/// One frame of HEVC 4:4:4 (Range Extensions, 256 by 64): what a phone
/// decodes once to learn whether its hardware decoder takes the format.
/// The system's lists of what a decoder supports leave this profile out,
/// so the only sure answer is to decode one.
static PROBE: &[u8] = include_bytes!("../assets/hevc-444-probe.hevc");

/// The probe frame, ready for a platform decoder.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Hevc444Probe {
    /// The VPS, SPS and PPS, without start codes.
    pub parameter_sets: Vec<Vec<u8>>,
    /// The picture's NAL units, each behind a 4-byte length.
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// The NAL units of a byte stream, without their start codes.
fn nal_units(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(n, &at)| {
            let mut end = starts.get(n + 1).map_or(stream.len(), |next| next - 3);
            // A four-byte start code's leading zero belongs to neither.
            while end > at && stream[end - 1] == 0 {
                end -= 1;
            }
            &stream[at..end]
        })
        .collect()
}

/// The frame a phone decodes to learn whether it takes HEVC 4:4:4.
#[uniffi::export]
pub fn hevc444_probe() -> Hevc444Probe {
    let mut parameter_sets = Vec::new();
    let mut data = Vec::new();
    for nal in nal_units(PROBE) {
        match (nal[0] >> 1) & 0x3f {
            // VPS, SPS, PPS.
            32..=34 => parameter_sets.push(nal.to_vec()),
            // Supplemental information: the picture does not need it.
            39 | 40 => {}
            _ => {
                data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                data.extend_from_slice(nal);
            }
        }
    }
    Hevc444Probe {
        parameter_sets,
        data,
        width: 256,
        height: 64,
    }
}

pub use pace_protocol::h264::{RecoveryProbe, recovery_probes};

/// A recovery probe, ready for a platform decoder (VideoToolbox,
/// MediaCodec).
#[derive(Debug, Clone, uniffi::Record)]
pub struct H264RecoveryProbe {
    /// The SPS and PPS, without start codes.
    pub parameter_sets: Vec<Vec<u8>>,
    /// The stream as a viewer that lost frames 5 to 18 gets it: each
    /// frame's slices, each behind a 4-byte length.
    pub frames: Vec<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// What the last pictures the frames decode to must be, oldest first:
    /// each a picture's samples (luma row by row, then Cb, then Cr) run
    /// through FNV-1a, 64-bit.
    pub pictures: Vec<u64>,
}

/// The streams a phone decodes, each as a viewer that lost 14 frames gets
/// it, to learn whether its decoder takes an H.264 recovery frame: it does
/// when every one ends in its pictures.
#[uniffi::export]
pub fn h264_recovery_probes() -> Vec<H264RecoveryProbe> {
    recovery_probes()
        .into_iter()
        .map(|probe| {
            let mut parameter_sets = Vec::new();
            let frames = probe
                .lossy
                .into_iter()
                .map(|frame| {
                    let mut data = Vec::new();
                    for nal in nal_units(frame) {
                        match nal[0] & 0x1f {
                            7 | 8 => parameter_sets.push(nal.to_vec()),
                            // Supplemental information and delimiters.
                            6 | 9 => {}
                            _ => {
                                data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                                data.extend_from_slice(nal);
                            }
                        }
                    }
                    data
                })
                .collect();
            H264RecoveryProbe {
                parameter_sets,
                frames,
                width: 256,
                height: 256,
                pictures: probe.pictures.to_vec(),
            }
        })
        .collect()
}

/// How soon before a key expires a device says so, in days: the desktop
/// app's Fleet page turns a computer amber at the same point.
const KEY_WARNING_DAYS: i64 = 30;

/// This device's Tailscale key is about to expire, or has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TailnetKeyWarning {
    pub title: String,
    pub detail: String,
    pub expired: bool,
}

fn key_warning(days: i64) -> Option<TailnetKeyWarning> {
    if days > KEY_WARNING_DAYS {
        return None;
    }
    let title = match days {
        d if d < 0 => "This Device's Tailscale Key Expired".to_owned(),
        0 => "This Device's Tailscale Key Expires Today".to_owned(),
        1 => "This Device's Tailscale Key Expires in 1 Day".to_owned(),
        d => format!("This Device's Tailscale Key Expires in {d} Days"),
    };
    let detail = if days < 0 {
        "It no longer reaches your computers through Tailscale. Sign in again in Settings, \
         Tailscale."
    } else {
        "When it expires, this device stops reaching your computers through Tailscale. Sign in \
         again in Settings, Tailscale, or turn off key expiry for it in Tailscale's admin console."
    };
    Some(TailnetKeyWarning {
        title,
        detail: detail.to_owned(),
        expired: days < 0,
    })
}

/// Whole days until the built-in node's key expires, negative once it
/// has: `None` with no built-in node in use, or a key that does not
/// expire.
async fn days_left() -> Option<i64> {
    pace_network::tailnet::built_in()?;
    let api = pace_network::tailscale::here()?;
    let me = api.status().await.ok()?.me;
    let node = api
        .devices()
        .await
        .ok()?
        .into_iter()
        .find(|n| n.stable_id == me.stable_id)?;
    let expires = node.key_expires? as i64;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    Some((expires - now).div_euclid(86_400))
}

#[uniffi::export]
impl Device {
    /// Whether the key of the Tailscale built into this app expires soon,
    /// in words. `None` when it does not, or this device does not use the
    /// built-in Tailscale. `days` stands in for the real number (debug
    /// builds, to see the words). Blocks; call it off the main thread.
    pub fn tailnet_key_warning(self: Arc<Self>, days: Option<i32>) -> Option<TailnetKeyWarning> {
        let days = match days {
            Some(days) => i64::from(days),
            None => runtime().block_on(days_left())?,
        };
        key_warning(days)
    }

    /// This device's Tailscale IP address, if either the Tailscale app or
    /// the built-in Tailscale node is connected. Non-blocking.
    pub fn tailnet_ip_string(self: Arc<Self>) -> Option<String> {
        self.tailnet_ip().map(|ip| ip.to_string())
    }
}
