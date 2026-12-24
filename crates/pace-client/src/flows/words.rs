//! Words more than one flow says.

use crate::{Device, flow::Problem};

/// What this device is called: "phone", "iPad", "device".
pub(crate) struct This {
    word: String,
    title: String,
}

impl This {
    pub(crate) fn of(device: &Device) -> Self {
        let (word, title) = device.called();
        Self { word, title }
    }
    /// "this phone", inside a sentence.
    pub(crate) fn lower(&self) -> String {
        format!("this {}", self.word)
    }
    /// "This phone", at a sentence's start.
    pub(crate) fn upper(&self) -> String {
        format!("This {}", self.word)
    }
    /// "This Phone", in a title.
    pub(crate) fn titled(&self) -> String {
        format!("This {}", self.title)
    }
}

/// Adding a device to the fleet, by one name wherever it is offered and
/// wherever an instruction names it: the Fleet page's button, a phone's
/// dock, the tray, the palette, and the dialog it opens.
pub const ADD_A_DEVICE: &str = "Add a Device";

/// How a new device joins, said the same wherever it is said, true on
/// every platform: a computer's Join a Fleet shows its own code at once
/// (with Enter Join Code Instead), a phone's takes the admin device's
/// (with Show a Join Code Instead). On the admin device, with its join
/// code showing.
pub(crate) const JOIN_BY_ITS_CODE: &str = "On the new device, open Pace Remote and choose Join a \
     Fleet. A phone or tablet scans this QR code. A computer shows a code of its own: choose Enter \
     Join Code Instead there, and type this one. You confirm the device here before it's added.";

/// The same, on the admin device about to type the new device's code.
pub(crate) fn join_by_their_code(can_scan: bool) -> String {
    format!(
        "On the new device, open Pace Remote and choose Join a Fleet. A computer shows its code \
         right away; a phone or tablet shows one under Show a Join Code Instead. {} that code \
         here.",
        if can_scan { "Scan or type" } else { "Type" }
    )
}

/// The same, on the new device about to type the admin device's code.
pub(crate) const JOIN_WITH_ADMIN_CODE: &str = "On an admin device in your fleet, open Pace \
     Remote, choose Add a Device, then Show Join Code. Scan its QR code or type the code under it.";

/// The same, on the new device showing its own code.
pub(crate) const JOIN_WITH_OWN_CODE: &str = "On an admin device, such as the one that started \
     your fleet, open Pace Remote, choose Add a Device, then Enter Join Code, and type this code. \
     A phone or tablet can scan it instead. If your admin device shows a code, choose Enter Join \
     Code Instead below and type that one.";

/// What a join code's field shows while empty: the codes are 10 or 16
/// characters, so it shows neither shape.
pub(crate) const CODE_PLACEHOLDER: &str = "Code from the other device";

/// A join code as typed, shown as the device that made it shows it once it
/// is whole ("bf4cq cgycz" is BF4CQ-CGYCZ); anything else as typed.
pub(crate) fn tidy_code(typed: String) -> String {
    match pace_network::join::JoinCode::parse_invite(&typed) {
        Ok(code) if !typed.trim().contains("://") => code.to_string(),
        _ => typed,
    }
}

/// What a name field says when nothing typed in it makes a name.
pub(crate) const NAME_RULE: &str = "Use at least one letter or digit.";

/// A name field's hint and error for what was typed: the name shows as
/// typed, so the hint is `usual`, unless the words are too long to show
/// (then it says the name they show as); the error, when nothing typed
/// makes a name.
pub(crate) fn name_note(typed: &str, usual: &str) -> (String, Option<String>) {
    let trimmed = typed.trim();
    // Nothing typed yet: the usual hint, never the name of the device
    // this runs on, which `named` would fall back to.
    if trimmed.is_empty() {
        return (usual.to_owned(), None);
    }
    match pace_cli::named(Some(trimmed.to_owned())) {
        Ok((name, None)) if name != trimmed => (format!("Shows as {name}."), None),
        Ok(_) => (usual.to_owned(), None),
        Err(_) if trimmed.is_empty() => (usual.to_owned(), None),
        Err(_) => (usual.to_owned(), Some(NAME_RULE.to_owned())),
    }
}

/// What a device's name field shows while empty: a name of the kind this
/// device is, as a person would write it.
pub(crate) fn name_placeholder(device: &Device) -> String {
    if device.desk.is_some() {
        return "e.g. Studio Desktop".to_owned();
    }
    let (word, _) = device.called();
    let kind = match word.as_str() {
        "iPad" => "iPad",
        "tablet" => "Tablet",
        _ if cfg!(target_os = "ios") => "iPhone",
        _ => "Phone",
    };
    format!("e.g. Sam's {kind}")
}

/// Why nothing of another computer opens on a host-only one.
pub const HOST_ONLY_HERE: &str = "This computer is host only, so it can't open your others.";

/// What a computer added as host only is, said once it is in.
pub(crate) const ADDED_HOST_ONLY: &str =
    "It's host only: your devices can open it, and it can't open them.";

pub(crate) const GROUP_RULE: &str =
    "Use letters, digits and spaces, starting and ending with a letter or digit.";

pub(crate) const NOT_ADMIN_GROUPS: &str =
    "Only an admin device (one holding the fleet key) changes your fleet's groups.";

/// Tailscale is off on a phone, where `needs` says what needs it.
pub(crate) fn tailscale_off(needs: &str) -> Problem {
    Problem::new(
        "Tailscale isn't connected here",
        format!("{needs} Open the Tailscale app and connect, then try again."),
    )
}

/// What a member is, in a sentence under its name: what it can do,
/// which is what keeping it costs.
pub(crate) fn what(member: &pace_network::fleet::Member) -> &'static str {
    match (member.host.is_some(), member.viewer.is_some()) {
        (true, true) => "A computer, which also opens your others",
        (true, false) => "A host-only computer, which opens none of your others",
        _ if member.admin => "An admin device, which opens your computers",
        _ => "A device that opens your computers",
    }
}

/// Which side of a join this device is on: the admin device adding
/// another (Add a Device), or the device joining.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JoinSide {
    Adding,
    Joining,
}

/// Why a join or an add didn't go through, both ways, in a person's words
/// with the next step: each refusal the other side gave by its reason
/// (`JoinRefusal`), each way it couldn't be reached by the way the code
/// named. Every flow that types, scans or shows a join code says it here.
pub(crate) fn join_failed(device: &Device, e: &anyhow::Error, side: JoinSide) -> Problem {
    use pace_cli::AddError;
    use pace_network::{NetError, join::CodeError};
    use pace_protocol::control::JoinRefusal;
    let adding = side == JoinSide::Adding;
    let other = if adding {
        "the new device"
    } else {
        "your admin device"
    };
    if let Some(e) = e.downcast_ref::<CodeError>() {
        return Problem::new("That code doesn't work", device.sentence(&e.to_string()));
    }
    let Some(e) = e.downcast_ref::<AddError>() else {
        return Problem::new(
            if adding {
                "Couldn't add it"
            } else {
                "Couldn't join your fleet"
            },
            device.said(e),
        );
    };
    match e {
        // Where the code said it waits: on the tailnet, or on this local
        // network for a device not on one.
        AddError::Unreachable(at, _) => {
            use pace_network::reach::{Way, way_to};
            let way = match way_to(*at, pace_network::tailnet::built_in().is_some()) {
                Way::Tailscale | Way::BuiltIn => ", and that both are connected to Tailscale",
                Way::Lan => ", and that both are on the same network",
                Way::Open | Way::Given => "",
            };
            Problem::new(
                "Nothing answered at that code",
                if adding {
                    format!("Check that the new device still shows this code{way}.")
                } else {
                    format!(
                        "Check that your admin device still shows it, under Add a Device{way}. A                          code works for 5 minutes."
                    )
                },
            )
        }
        AddError::NotYours(_) => Problem::new(
            "That device belongs to someone else",
            "Tailscale says it belongs to another person on your tailnet. Only your own devices \
             can be in your fleet.",
        ),
        AddError::NoTailscale(_, e) => Problem::new(
            "Can't check that device with Tailscale",
            format!(
                "Pace Remote asks Tailscale whose device it is first, and Tailscale didn't \
                 answer: {e}. Check that Tailscale is running here."
            ),
        ),
        AddError::CodeSpent => Problem::new(
            "That join code stopped working",
            "Three wrong codes were typed for it. Make a new one, and type it on the new device.",
        ),
        AddError::Pairing(NetError::JoinRefused(why, _)) => match (why, adding) {
            (JoinRefusal::WrongCode, true) => Problem::new(
                "That code didn't match",
                "Check it against the code the new device shows now, and type it again. After \
                 three wrong codes, it needs a new one.",
            ),
            (JoinRefusal::WrongCode, false) => Problem::new(
                "That code didn't match",
                "Type the code your admin device shows now. Each code works once, for 5 \
                 minutes, so an older one won't.",
            ),
            (JoinRefusal::CodeSpent, true) => Problem::new(
                "The new device stopped taking that code",
                "Three wrong codes were typed. On the new device, choose Show a New Join Code, \
                 and type the new one here.",
            ),
            (JoinRefusal::CodeSpent, false) => Problem::new(
                "Your admin device stopped taking that code",
                "Three wrong codes were typed. On your admin device, choose Make a New Join \
                 Code, and type the new one here.",
            ),
            (JoinRefusal::NotWaiting, true) => Problem::new(
                "That code reached a device that isn't joining",
                "Check it against the code the new device shows now.",
            ),
            (JoinRefusal::NotWaiting, false) => Problem::new(
                "That code reached a device that isn't adding one",
                "On your admin device, choose Add a Device, then Show Join Code, and type the \
                 code it shows.",
            ),
            (JoinRefusal::Declined, _) => Problem::new(
                "Your admin device didn't add it",
                "Cancel was chosen there. To try again, type the new code it shows.",
            ),
            (JoinRefusal::KeyLocked, _) => Problem::new(
                "Your admin device couldn't add it",
                "It couldn't unlock its fleet key. Try the same code again, and confirm it's you \
                 there when it asks.",
            ),
            (JoinRefusal::KeyNotKept, _) => Problem::new(
                "The new device didn't keep the fleet key",
                "It was declined when its system asked, so nothing was added. The same code \
                 still works: type it again, and confirm on the new device.",
            ),
        },
        AddError::Pairing(NetError::Fleet(reason)) if reason == pace_network::join::NOT_SHARING => {
            Problem::new(
                "It isn't sharing its screen",
                "Host Only is for a computer your devices open. On it, turn on Share This \
                 Computer's Screen and join again, or turn Host Only off here.",
            )
        }
        AddError::Pairing(NetError::Fleet(reason)) if reason.contains("prove") => Problem::new(
            "That code didn't match",
            format!("Check the code {other} shows, and try again."),
        ),
        AddError::Pairing(e) => Problem::new(
            if adding {
                "Couldn't add it"
            } else {
                "Couldn't join your fleet"
            },
            device.sentence(&e.to_string()),
        ),
    }
}

/// A fleet's ID in groups of four, easier to compare by eye.
/// A key's fingerprint as a person compares it: its hex in fours, without
/// the `sha256:` a program reads it by.
pub(crate) fn fingerprint(key: &pace_network::Fingerprint) -> String {
    let text = key.to_string();
    in_fours(text.strip_prefix("sha256:").unwrap_or(&text))
}

pub(crate) fn in_fours(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A device's own join code ran out ([`pace_cli::JOIN_CODE_LIFETIME`]).
pub(crate) fn join_code_ran_out() -> Problem {
    Problem::new(
        "That join code ran out",
        "A join code works for 15 minutes, so an old one can't be used later.",
    )
}
