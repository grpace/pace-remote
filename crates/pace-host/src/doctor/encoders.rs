//! Which encoders this computer has, and what a software one needs.

use super::*;

/// One GPU encoder as `--json` reports it.
pub(super) fn encoder_json(found: &Found) -> serde_json::Value {
    let device = &found.pick.device;
    serde_json::json!({
        "name": found.pick.kind.label(),
        "gpu": device.name,
        "vendor": format!("{:04x}", device.vendor),
        "driver": device.driver,
        "note": found.note,
        "formats": found.formats.iter().map(|(format, tried)| match tried {
            Ok(trial) => serde_json::json!({
                "format": format.to_string(),
                "ok": true,
                "open_ms": trial.open_ms,
                "first_frame_ms": trial.first_frame_ms,
                "frame_ms": trial.frame_ms,
            }),
            Err(why) => serde_json::json!({
                "format": format.to_string(),
                "ok": false,
                "why": why,
            }),
        }).collect::<Vec<_>>(),
    })
}
/// One check for the GPU's encoders and one for the software encoder. The
/// host needs one that works, not both, so each is required only when the
/// other has failed. When neither works, the software one is what fails
/// wherever it is the one a person can put in place with a single
/// download (everywhere but a Mac, whose hardware encoder is the one every
/// Mac has).
///
/// Every GPU encoder found is tried now, with every format it might make
/// (`encode::survey`): the first check's line names the one a session
/// would use, and the lines returned beside the checks say how each of
/// them fared, with the driver it ran on, for a report.
pub(super) fn encoders() -> ([Check; 2], Vec<Found>) {
    let config = EncoderConfig {
        width: 640,
        height: 360,
        fps: 60,
        bitrate_kbps: 2000,
        format: crate::encode::H264_420,
        preset: crate::encode::PresetChoice::default(),
        source: None,
        h264_baseline: false,
    };
    let found = crate::encode::survey(&crate::encode::Link::None);
    // The first that works is the one a session takes.
    let used = found.iter().find(|f| !f.working().is_empty());
    let software = OpenH264::open(config);
    let (hardware_ok, software_ok) = (used.is_some(), software.is_ok());
    let hevc = used.is_some_and(|f| {
        f.working()
            .iter()
            .any(|format| format.codec == crate::encode::Codec::Hevc)
    });
    let hardware = match used {
        Some(f) => Check {
            name: "Hardware Encoder",
            purpose: "Encoding the stream on the GPU",
            ok: true,
            required: false,
            detail: format!(
                "{}, {}; used by default. {}",
                f.pick.name(),
                f.working()
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                // A device on a slow connection is given a second encode
                // of its own, when the GPU has a session for one.
                match crate::encode::two_at_once(
                    &f.pick,
                    f.working()[0],
                    &crate::encode::Link::None
                ) {
                    Ok(()) => "A second encode opens beside it, for a device on a slower \
                               connection"
                        .to_owned(),
                    Err(why) => format!(
                        "No second encode opens beside it just now ({why}), so a device on a \
                         slower connection would share the one picture and lower it for the \
                         others"
                    ),
                }
            ),
            fix: None,
        },
        None => Check {
            name: "Hardware Encoder",
            purpose: "Encoding the stream on the GPU",
            ok: false,
            required: !software_ok && cfg!(target_os = "macos"),
            detail: if found.is_empty() {
                crate::encode::none_found()
            } else {
                match crate::vram::nearly_full() {
                    Some(full) => {
                        format!("none of this computer's GPU encoders would start: {full}")
                    }
                    None => "none of this computer's GPU encoders would start".to_owned(),
                }
            },
            fix: Some(if software_ok {
                format!(
                    "Pace Remote encodes in software instead, which costs CPU time. {}",
                    hardware_hint()
                )
            } else {
                hardware_hint()
            }),
        },
    };
    let software = match software {
        Ok(encoder) => Check {
            name: "Software Encoder",
            purpose: "Encoding the stream on the CPU when the GPU can't",
            ok: true,
            required: false,
            detail: format!(
                "{} ({}); {}",
                encoder.describe(),
                encoder.origin(),
                if hardware_ok {
                    "used with --encoder software, and when the GPU's encoder fails"
                } else {
                    "used by default"
                }
            ),
            fix: None,
        },
        // What happened, the one action that gets Cisco's library, and
        // what on this computer needs no OpenH264 at all.
        Err(e) => Check {
            name: "Software Encoder",
            purpose: "Encoding the stream on the CPU when the GPU can't",
            ok: false,
            required: !hardware_ok,
            detail: format!("{e:#}"),
            fix: Some(format!(
                "{} {}",
                crate::codec::how_to_get(),
                software_alternatives(hardware_ok, hevc)
            )),
        },
    };
    #[cfg(unix)]
    let (hardware, software) = as_the_service_finds(hardware, software);
    ([hardware, software], found)
}

/// On a computer whose host is a system service, the two encoder checks
/// as the service itself finds them. The service runs as an account of
/// its own: it cannot read the OpenH264 in anyone's folder, and a GPU's
/// encoder may open for a person signed in and not for it. What it says
/// in the file it keeps for every account to read is what counts.
#[cfg(unix)]
fn as_the_service_finds(mut hardware: Check, mut software: Check) -> (Check, Check) {
    let Some(said) = crate::system::install::status().and_then(|status| status.said) else {
        return (hardware, software);
    };
    match &said.encoder {
        Some(line) => {
            hardware.detail = format!(
                "the system service, at its last connection: {line}. (Tried just now as \
                 you: {})",
                hardware.detail
            );
        }
        None => {
            hardware.detail = format!(
                "{} (tried just now as you; the system service runs as an account of its own and \
                 tries this computer's GPU encoders when a device connects: `pace share` then \
                 says which it used)",
                hardware.detail
            );
        }
    }
    match said.software {
        Some(Ok(library)) => {
            software.ok = true;
            software.required = false;
            software.detail = format!("{library}, as the system service finds it");
            software.fix = None;
        }
        Some(Err(why)) => {
            software.ok = false;
            software.detail = format!("the system service has none: {why}");
            // The one action first: the app makes a button of it.
            software.fix = Some(format!(
                "{} The service can't read a copy in anyone's own folder.",
                crate::codec::how_to_get()
            ));
        }
        None => {}
    }
    (hardware, software)
}

/// The ways to share without the download `codec::how_to_get` names: the
/// system's own package of Cisco's binary, and a GPU encoder, which needs
/// no OpenH264 at all.
fn software_alternatives(hardware_ok: bool, hevc: bool) -> String {
    let gpu = if hardware_ok {
        format!(
            "Neither is needed to share from here: this computer's GPU encodes H.264{}. OpenH264 \
             is what Pace Remote falls back to when the GPU encoder won't start.",
            if hevc {
                ", and HEVC for devices that take it"
            } else {
                ""
            }
        )
    } else {
        format!(
            "A GPU encoder needs no OpenH264 at all: {}",
            hardware_hint()
        )
    };
    match crate::codec::other_ways() {
        Some(other) => format!("{other} {gpu}"),
        None => gpu,
    }
    .trim()
    .to_owned()
}
