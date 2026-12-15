//! Who else has a computer open, in words: every one of a person's
//! devices may view and control a computer at once, and each app says who
//! the others are in the same words (the Session Bar's Here Now, and a
//! notice when one arrives or leaves).
//!
//! A guest is among them, always called "Guest" and the name it gave
//! itself: its own word, never to be taken for one of the person's
//! devices. A guest, for its part, is told only that the owner is there.

/// Another device that has the same computer open now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OtherDevice {
    /// The host's number for its session.
    pub id: u32,
    /// Its name in the fleet; empty when the host's roster does not list
    /// it. A guest's is the name it gave itself.
    pub name: String,
    /// A guest: someone outside the fleet, let in by an invite.
    pub guest: bool,
    /// What a guest may do, as one of the owner's devices is told it:
    /// false for anything else.
    pub controller: bool,
    /// A guest may use the keyboard and mouse; false for anything else.
    pub keyboard_mouse: bool,
    /// As a guest is told it: the owner's devices, however many, as one
    /// entry without a name.
    pub owner: bool,
    /// The one monitor a guest sees, by the name this device's list of
    /// the computer's monitors gives it ("Dell U2720Q (Left)"); empty for
    /// a guest that sees every screen, and for anything else.
    pub screen: String,
    /// A guest sent nothing of the picture now: it may see one monitor,
    /// and the computer shows something else (`Session::take_guest_blank`
    /// says why, once, with what puts it right). False for anything else.
    pub sees_nothing: bool,
}

fn called(device: &OtherDevice) -> std::borrow::Cow<'_, str> {
    if device.owner {
        "the owner".into()
    } else if device.guest {
        format!("Guest {}", device.name).into()
    } else if device.name.is_empty() {
        "another device".into()
    } else {
        device.name.as_str().into()
    }
}

/// What a guest may do, where it labels something: "Controller",
/// "Controller, Keyboard and Mouse", "Keyboard and Mouse", "Watching".
pub(crate) fn seat_words(controller: bool, keyboard_mouse: bool) -> &'static str {
    match (controller, keyboard_mouse) {
        (true, true) => "Controller, Keyboard and Mouse",
        (true, false) => "Controller",
        (false, true) => "Keyboard and Mouse",
        (false, false) => "Watching",
    }
}

/// One guest's line in Here Now: "Guest: Sam (iPhone) · Controller".
/// Empty for a device that is not a guest.
pub fn guest_line(device: OtherDevice) -> String {
    if !device.guest {
        return String::new();
    }
    let screen = if device.screen.is_empty() {
        String::new()
    } else {
        format!(" \u{b7} {} Only", device.screen)
    };
    format!(
        "Guest: {} \u{b7} {}{screen}{}",
        device.name,
        seat_words(device.controller, device.keyboard_mouse),
        if device.sees_nothing {
            " \u{b7} Sees Nothing Now"
        } else {
            ""
        }
    )
}

/// How Here Now names `device`: a guest always as a guest, with what it
/// may do where this device is told it (it is no guest itself, `as_guest`
/// false); the owner, as a guest is told of it.
#[uniffi::export]
pub fn here_name(device: OtherDevice, as_guest: bool) -> String {
    match device {
        d if d.guest && !as_guest => guest_line(d),
        d if d.guest => format!("Guest {}", d.name),
        d if d.owner => "The Owner".into(),
        d if d.name.is_empty() => "Another Device".into(),
        d => d.name,
    }
}

/// Names as a sentence's end: "laptop", "laptop and tablet", "laptop,
/// tablet and phone".
pub(crate) fn listed(devices: &[OtherDevice]) -> String {
    match devices {
        [] => String::new(),
        [one] => called(one).into_owned(),
        [first @ .., last] => format!(
            "{} and {}",
            first
                .iter()
                .map(|d| called(d).into_owned())
                .collect::<Vec<_>>()
                .join(", "),
            called(last)
        ),
    }
}

/// Fleet members as people named them ("Dad's Pixel"), by the name a
/// computer knows them by ("dads-pixel"), which stays their address.
#[derive(Debug, Default, Clone)]
pub(crate) struct Shown(std::collections::HashMap<String, String>);

impl Shown {
    pub(crate) fn of(fleet: Option<&pace_network::fleet::Fleet>) -> Self {
        Self(
            fleet
                .map(|f| {
                    f.roster
                        .members
                        .iter()
                        .filter(|m| m.shown() != m.name)
                        .map(|m| (m.name.to_ascii_lowercase(), m.shown().to_owned()))
                        .collect()
                })
                .unwrap_or_default(),
        )
    }

    /// `name`'s shown name, else `name`.
    pub(crate) fn name(&self, name: &str) -> String {
        self.0
            .get(&name.to_ascii_lowercase())
            .cloned()
            .unwrap_or_else(|| name.to_owned())
    }
}

/// One line for the Session Bar while other devices are here: "Also Open
/// on laptop and tablet". Empty when this device is alone.
#[uniffi::export]
pub fn here_now_label(others: Vec<OtherDevice>) -> String {
    if others.is_empty() {
        String::new()
    } else if others.iter().all(|d| d.guest || d.owner) {
        // Guests, or what a guest is told: people, not devices it is
        // "open on".
        format!("Also Here: {}", listed(&others))
    } else {
        format!("Also Open on {}", listed(&others))
    }
}

/// The number on the Session Bar's Guests button, 0 for none. For the
/// computer's owner it counts guests only: the owner's own other devices
/// are listed under Here Now in its menu, never counted as guests. A
/// guest's button is Here Now, and counts everyone else here.
#[uniffi::export]
pub fn here_button_count(others: Vec<OtherDevice>, guest: bool) -> u32 {
    let counted = others.iter().filter(|d| guest || d.guest).count();
    u32::try_from(counted).unwrap_or(u32::MAX)
}

/// What to say to a device that has just opened `host` and finds
/// `others` there already: the lines of a notice, or none when it is
/// alone.
pub(crate) fn found_here(host: &str, others: &[OtherDevice]) -> Vec<String> {
    if others.is_empty() {
        return Vec::new();
    }
    // As a guest hears it.
    if others.iter().any(|d| d.owner) {
        return vec![
            format!(
                "{} {} here too.",
                pace_protocol::text::sentence_start(&listed(others)),
                is_are(others)
            ),
            "Everyone sees the same screen.".to_owned(),
        ];
    }
    if others.iter().all(|d| d.guest) {
        return vec![
            format!("{} {} watching {host}.", listed(others), is_are(others)),
            guest_may(others),
        ];
    }
    vec![
        format!("{host} is open on {} too.", listed(others)),
        "Every device sees the same screen and can use it at the same time.".to_owned(),
    ]
}

/// What a guest may do, said to the owner as `guests` arrive: which
/// screen they see, where one sees a single monitor.
fn guest_may(guests: &[OtherDevice]) -> String {
    let sees = match guests {
        [one] if !one.screen.is_empty() => format!("sees only {} and hears it", one.screen),
        _ => "sees and hears it".to_owned(),
    };
    format!(
        "A guest {sees}, and can use one controller. The keyboard and mouse are yours to give, \
         under Invite a Guest."
    )
}

fn is_are(devices: &[OtherDevice]) -> &'static str {
    if devices.len() > 1 { "are" } else { "is" }
}

/// What to say when the other devices on `host` changed from `before` to
/// `now`: the lines of a notice, or none when nobody arrived or left.
pub(crate) fn here_now_notice(
    host: String,
    before: Vec<OtherDevice>,
    now: Vec<OtherDevice>,
) -> Vec<String> {
    pace_protocol::text::know_names(before.iter().chain(&now).map(|d| d.name.as_str()));
    let arrived: Vec<OtherDevice> = now
        .iter()
        .filter(|d| !before.iter().any(|b| b.id == d.id))
        .cloned()
        .collect();
    let left: Vec<OtherDevice> = before
        .iter()
        .filter(|d| !now.iter().any(|n| n.id == d.id))
        .cloned()
        .collect();
    // The same device back on a new connection is neither.
    let same = |a: &[OtherDevice], b: &[OtherDevice]| {
        let mut a: Vec<&str> = a.iter().map(|d| d.name.as_str()).collect();
        let mut b: Vec<&str> = b.iter().map(|d| d.name.as_str()).collect();
        a.sort_unstable();
        b.sort_unstable();
        a == b && a.iter().all(|name| !name.is_empty())
    };
    if arrived.is_empty() && left.is_empty() || same(&arrived, &left) {
        return Vec::new();
    }
    // A device's name is written as it is, at the start of a sentence
    // too: only "another device" and "the owner" take a capital there.
    let first = |devices: &[OtherDevice], rest: String| {
        if devices
            .first()
            .is_some_and(|d| d.owner || (d.name.is_empty() && !d.guest))
        {
            pace_protocol::text::sentence_start(&rest)
        } else {
            rest
        }
    };
    // Guests come and go as people do, and a guest is told the same of
    // the owner.
    if !arrived.is_empty() && arrived.iter().all(|d| d.guest || d.owner) {
        let mut lines = vec![first(
            &arrived,
            format!("{} joined {host}.", listed(&arrived)),
        )];
        if arrived.iter().all(|d| d.guest) && !now.iter().any(|d| d.owner) && before.is_empty() {
            lines.push(guest_may(&arrived));
        }
        return lines;
    }
    if !arrived.is_empty() {
        let (who, they) = (listed(&arrived), arrived.len() > 1);
        return vec![
            first(&arrived, format!("{who} opened {host} too.")),
            format!(
                "{} the same screen and can use it at the same time.",
                if they { "They see" } else { "It sees" }
            ),
        ];
    }
    let mut lines = vec![first(
        &left,
        format!("{} disconnected from {host}.", listed(&left)),
    )];
    if !now.is_empty() {
        lines.push(format!("Still open on {}.", listed(&now)));
    }
    lines
}
