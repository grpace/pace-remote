//! The fleet screen: every machine as a card, the ones opened last
//! first; the sessions open now; and the way into each flow that changes
//! the fleet (`crate::flow`).

use crate::{
    app::{App, Dialog},
    ops::{self, Action, Open},
    tailnet::Device,
    theme::{self, Type, size, space},
    widgets::{self, Button, DeviceKind, Icon, IconButton, Lamp, MenuRow},
};
use eframe::egui::{self, Id, Key, Rect, Sense, Ui, Vec2, pos2, vec2};
use pace_network::fleet::Member;
use pace_network::lock::Locked;
use std::time::Duration;

/// Adding a device to the fleet, by the one name every app gives it.
pub use pace_client::ADD_A_DEVICE;
use pace_client::HOST_ONLY_HERE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    ThisDevice,
    /// A session from here shows its picture.
    Open,
    /// A session from here is starting: no picture yet.
    Connecting,
    /// A session from here dropped, or its host went quiet, and is coming
    /// back.
    Reconnecting,
    /// A session from here is connected, and its host sends no picture.
    NoPicture,
    Ready,
    /// Its host answers, and other devices have its screen open
    /// (`Row::open_on` names them). Opening it joins them.
    InUse,
    /// On the tailnet, but its host does not answer.
    NotSharing,
    Offline,
    Online,
    Checking,
    Unknown,
    /// A viewing device whose tailnet address the fleet knows, and
    /// Tailscale's list does not show.
    NotOnTailnet,
    /// Asked to wake; waiting for it to answer.
    Waking,
    /// A viewing device no device in Tailscale's list can honestly be
    /// matched to: the fleet has no tailnet address for it, and no device
    /// there has its name. Whether it is online can't be told.
    Unmatched,
    /// A device with this computer's screen open now, as the sign says.
    Viewing,
}

impl Status {
    /// Its host answers: it can be opened (beside whichever devices have
    /// it open already).
    pub fn answers(self) -> bool {
        matches!(self, Status::Ready | Status::InUse)
    }

    /// A session from here is open on it, whatever it is doing.
    pub fn in_session(self) -> bool {
        matches!(
            self,
            Status::Open | Status::Connecting | Status::Reconnecting | Status::NoPicture
        )
    }

    /// The status as a lamp and a word.
    pub fn shown(self) -> (Lamp, &'static str) {
        match self {
            Status::ThisDevice => (Lamp::Idle, "You're Here"),
            Status::Open => (Lamp::Live, "Open Now"),
            Status::Connecting => (Lamp::Working, "Connecting"),
            Status::Reconnecting => (Lamp::Working, "Reconnecting"),
            Status::NoPicture => (Lamp::Attention, "No Picture"),
            Status::Ready => (Lamp::Live, "Ready"),
            Status::InUse => (Lamp::Live, "Open Elsewhere"),
            Status::NotSharing => (Lamp::Attention, "Not Sharing"),
            Status::Offline => (Lamp::Idle, "Offline"),
            Status::Online => (Lamp::Live, "Online"),
            Status::Checking => (Lamp::Idle, "Checking"),
            Status::Unknown => (Lamp::Attention, "Not Answering"),
            Status::NotOnTailnet => (Lamp::Idle, "Not on Your Tailnet"),
            Status::Waking => (Lamp::Working, "Waking"),
            // Nothing honest to say: no word at all.
            Status::Unmatched => (Lamp::Idle, ""),
            Status::Viewing => (Lamp::Live, pace_sign::VIEWING_HERE),
        }
    }
}

#[derive(Clone)]
pub struct Row {
    pub member: Member,
    pub me: bool,
    pub computer: bool,
    /// This computer is host only: nothing of another opens here.
    pub barred: bool,
    pub status: Status,
    pub kind: DeviceKind,
    /// Tailscale's name for its operating system.
    pub os: Option<String>,
    /// Days until its Tailscale key expires, when expiry is on.
    pub expires_in: Option<i64>,
    pub why: Option<String>,
    /// SSH as the host said at the last check: `None` when it has not
    /// said, `Some(None)` when SSH is off, else its port.
    pub ssh: Option<Option<u16>>,
    /// The version its host said it runs at the last check.
    pub version: Option<String>,
    /// The other devices that have it open, by the roster's names, as
    /// its host said at the last check.
    pub open_on: Vec<String>,
    /// Its guests watching, by the names they gave, as its host said at
    /// the last check.
    pub guests: Vec<String>,
    /// The way it was reached, where it labels something: empty for this
    /// machine itself and for one that did not answer.
    pub way: String,
    /// When it was last opened from here, in Unix seconds.
    pub opened: Option<u64>,
    /// Its last wake card says it can be woken.
    pub wakeable: bool,
    /// What it last said when it answered here.
    pub seen: Option<pace_client::LastSeen>,
}

impl Row {
    /// Another computer of the fleet.
    pub fn openable(&self) -> bool {
        self.computer && !self.me
    }

    /// It answers, and may be opened from here.
    pub fn opens(&self) -> bool {
        self.status.answers() && !self.barred
    }

    /// Its one status. A Tailscale key that expires within 30 days turns a
    /// live status amber and says so, because the machine drops off the
    /// tailnet then; `long` says when (the table has the room).
    pub fn shown(&self, long: bool) -> (Lamp, String) {
        let (lamp, word) = self.status.shown();
        let word = match self.status {
            Status::InUse => pace_client::open_on_label(self.open_on.clone(), self.guests.clone()),
            _ => word.to_owned(),
        };
        let word = word.as_str();
        match self.expires_in.filter(|d| *d <= 30) {
            Some(days) if lamp == Lamp::Live => {
                let word = match days {
                    d if d < 0 => "Key Expired".to_owned(),
                    0 => "Key Expires Today".to_owned(),
                    _ if !long => "Key Expiring".to_owned(),
                    1 => "Key Expires in 1 Day".to_owned(),
                    d => format!("Key Expires in {d} Days"),
                };
                let lamp = if days < 0 {
                    Lamp::Failed
                } else {
                    Lamp::Attention
                };
                (lamp, word)
            }
            _ => (lamp, word.to_owned()),
        }
    }

    /// Whether Wake is what it needs now: a computer that is offline or
    /// not answering, whose last word says it can be woken.
    pub fn can_wake(&self) -> bool {
        self.openable()
            && !self.barred
            && self.wakeable
            && matches!(self.status, Status::Offline | Status::Unknown)
    }

    /// A computer that doesn't answer now, as far as this device can tell.
    pub fn out_of_reach(&self) -> bool {
        self.openable() && matches!(self.status, Status::Offline | Status::Unknown)
    }

    /// What it last said, while that is what its card shows: from when
    /// it stopped answering, and until the first check after a start.
    fn stale(&self) -> Option<&pace_client::LastSeen> {
        self.seen.as_ref().filter(|_| {
            self.openable()
                && matches!(
                    self.status,
                    Status::Offline | Status::Unknown | Status::NotSharing | Status::Checking
                )
        })
    }

    /// Why what needs the computer can't run now, while it is out of reach.
    fn out_of_reach_words(&self) -> String {
        let name = self.member.shown();
        match self.status {
            _ if self.barred => HOST_ONLY_HERE.to_owned(),
            Status::Offline => format!("{name} is offline."),
            _ => format!("{name} isn't answering."),
        }
    }

    /// Whether its host runs an older version than this app.
    pub fn older(&self) -> bool {
        self.openable() && self.version.as_deref().is_some_and(behind)
    }
}

/// What kind of machine to draw: from what Tailscale says it runs and,
/// where that leaves a choice, from its name.
pub fn device_kind(name: &str, os: Option<&str>, computer: bool) -> DeviceKind {
    use pace_client::NamedKind;
    let named = pace_client::named_kind(name.to_owned());
    let has = |words: &[&str]| {
        let name = name.to_lowercase();
        words.iter().any(|w| name.contains(w))
    };
    let os = os.map(str::to_lowercase);
    match os.as_deref() {
        Some("ios") | Some("ipados") => {
            if has(&["ipad", "tablet"]) {
                DeviceKind::Tablet
            } else {
                DeviceKind::Phone
            }
        }
        Some("android") => {
            if has(&["tablet", "tab", "pad"]) {
                DeviceKind::Tablet
            } else {
                DeviceKind::Phone
            }
        }
        _ if named == NamedKind::Server => DeviceKind::Server,
        _ if named == NamedKind::Laptop => DeviceKind::Laptop,
        Some(_) if computer => DeviceKind::Desktop,
        Some(_) => DeviceKind::Laptop,
        None if named == NamedKind::Phone => DeviceKind::Phone,
        None if named == NamedKind::Tablet => DeviceKind::Tablet,
        None if computer => DeviceKind::Desktop,
        None => DeviceKind::Laptop,
    }
}

/// What a computer's wake card says it is, over what its name suggests.
/// A tower that serves is a desktop to its firmware, so a name that says
/// server stays one; a name never makes a laptop of a desktop.
fn said_kind(chassis: Option<pace_protocol::wake::Chassis>, named: DeviceKind) -> DeviceKind {
    use pace_protocol::wake::Chassis;
    match chassis {
        Some(Chassis::Laptop) => DeviceKind::Laptop,
        Some(Chassis::Server) => DeviceKind::Server,
        Some(Chassis::Desktop) if named != DeviceKind::Server => DeviceKind::Desktop,
        _ => named,
    }
}

/// Each member's device in Tailscale's list, matched on what survives a
/// name in the fleet that differs from the name in Tailscale: this device
/// is `me`; a member whose tailnet address the roster keeps (an admin's
/// own, a device that joined with its code) is the device with that
/// address; a computer is the device its host's address names. Only a
/// member with neither falls back to its name, and only to a device no
/// other member was matched to by address, so one device is never shown
/// as two members. `None` where no match can be made honestly.
fn match_devices<'a>(
    members: &[Member],
    me: Option<&str>,
    devices: &'a [Device],
) -> Vec<Option<&'a Device>> {
    let by_address = |m: &Member| -> Option<usize> {
        if me == Some(m.name.as_str()) {
            return devices.iter().position(|d| d.me);
        }
        if let Some(ip) = m.tailnet
            && let Some(i) = devices.iter().position(|d| d.addresses.contains(&ip))
        {
            return Some(i);
        }
        m.address
            .as_deref()
            .and_then(|a| devices.iter().position(|d| d.matches(a)))
    };
    let mut found: Vec<Option<usize>> = members.iter().map(by_address).collect();
    let claimed: std::collections::HashSet<usize> = found.iter().flatten().copied().collect();
    for (m, slot) in members.iter().zip(found.iter_mut()) {
        if slot.is_none() && m.tailnet.is_none() && m.address.is_none() {
            *slot = devices.iter().enumerate().position(|(i, d)| {
                !d.me && !claimed.contains(&i) && d.short.eq_ignore_ascii_case(&m.name)
            });
        }
    }
    found.into_iter().map(|i| i.map(|i| &devices[i])).collect()
}

/// `Windows`, `macOS`, `Linux` from Tailscale's word.
fn os_words(os: &str) -> String {
    match os.to_lowercase().as_str() {
        "windows" => "Windows".into(),
        "macos" => "macOS".into(),
        "linux" => "Linux".into(),
        "ios" => "iOS".into(),
        "android" => "Android".into(),
        "freebsd" => "FreeBSD".into(),
        _ => os.to_owned(),
    }
}

/// `7 ms` from a round trip.
pub fn ms(rtt: Duration) -> String {
    format!("{} ms", rtt.as_millis().max(1))
}

impl App {
    pub fn rows(&self) -> Vec<Row> {
        let Some(snap) = &self.snap else {
            return Vec::new();
        };
        let me = snap.me().map(|m| m.name.clone());
        let devices = self.devices();
        let now = pace_cli::now_secs() as i64;
        let found = match_devices(&snap.members, me.as_deref(), devices);
        // Who has this computer's own screen open, as its host said.
        let here: Vec<String> = snap
            .me()
            .and_then(|m| m.host)
            .and_then(|h| self.probes.get(&h))
            .and_then(|p| p.as_ref().ok())
            .and_then(|p| p.services.as_ref())
            .map(|s| s.viewers.clone())
            .unwrap_or_default();
        let mut rows: Vec<Row> = snap
            .members
            .iter()
            .zip(found)
            .map(|(m, device)| {
                let is_me = me.as_deref() == Some(m.name.as_str());
                let online = device.map(|d| d.online);
                let probe = m.host.and_then(|h| self.probes.get(&h));
                let mut why = None;
                let status = if is_me {
                    Status::ThisDevice
                } else if m.host.is_none() && here.iter().any(|n| n.eq_ignore_ascii_case(&m.name)) {
                    // Told on this computer's own app, as on its sign.
                    Status::Viewing
                } else if self.waking.contains(&m.name) && !matches!(probe, Some(Ok(_))) {
                    Status::Waking
                } else if let Some(state) = self.session_state(&m.name).filter(|s| !s.over()) {
                    // The session's own word; an ended one is the
                    // computer's again.
                    match &state {
                        ops::SessionState::Live => Status::Open,
                        ops::SessionState::Connecting | ops::SessionState::AskingOwner(_) => {
                            Status::Connecting
                        }
                        ops::SessionState::NoPicture => Status::NoPicture,
                        _ => Status::Reconnecting,
                    }
                } else if m.host.is_some() {
                    match (probe, online) {
                        (Some(Ok(p)), _)
                            if !open_elsewhere(p, me.as_deref()).is_empty()
                                || !watching(p).is_empty() =>
                        {
                            Status::InUse
                        }
                        (Some(Ok(_)), _) => Status::Ready,
                        (_, Some(false)) => Status::Offline,
                        (Some(Err(e)), _) => {
                            why = Some(e.clone());
                            if online == Some(true) {
                                Status::NotSharing
                            } else {
                                Status::Unknown
                            }
                        }
                        (None, _) => Status::Checking,
                    }
                } else {
                    match online {
                        Some(true) => Status::Online,
                        Some(false) => Status::Offline,
                        // Its address is known, and Tailscale lists
                        // no device there.
                        None if self.tailnet.is_some() && m.tailnet.is_some() => {
                            Status::NotOnTailnet
                        }
                        None if self.tailnet.is_some() => {
                            why = Some(format!(
                                "no device on your tailnet is called {}, and the fleet has no \
                                 tailnet address for it",
                                m.name
                            ));
                            Status::Unmatched
                        }
                        None => Status::Unknown,
                    }
                };
                let os = device.and_then(|d| d.os.clone());
                let services = match probe {
                    Some(Ok(p)) => p.services.as_ref(),
                    _ => None,
                };
                Row {
                    me: is_me,
                    computer: m.host.is_some(),
                    barred: snap.host_only,
                    status,
                    kind: said_kind(
                        snap.chassis.get(&m.name).copied(),
                        device_kind(
                            &format!("{} {}", m.shown(), m.name),
                            os.as_deref(),
                            m.host.is_some(),
                        ),
                    ),
                    os,
                    expires_in: device
                        .and_then(|d| d.key_expires)
                        // Whole days left, rounded up: nine days less a
                        // minute is still "9 days".
                        .map(|t| (t as i64 - now + 86_399).div_euclid(86_400)),
                    why,
                    ssh: services.map(|s| s.ssh),
                    version: services.map(|s| s.version.clone()),
                    open_on: match probe {
                        // The devices as people named them.
                        Some(Ok(p)) if status == Status::InUse => open_elsewhere(p, me.as_deref())
                            .into_iter()
                            .map(|n| {
                                snap.members
                                    .iter()
                                    .find(|o| o.name.eq_ignore_ascii_case(&n))
                                    .map_or(n, |o| o.shown().to_owned())
                            })
                            .collect(),
                        _ => Vec::new(),
                    },
                    guests: match probe {
                        Some(Ok(p)) if status == Status::InUse => watching(p),
                        _ => Vec::new(),
                    },
                    way: match probe {
                        Some(Ok(p)) if p.way != pace_network::reach::Way::Given => {
                            p.way.label().to_owned()
                        }
                        _ => String::new(),
                    },
                    opened: self.settings.opened.get(&m.name).copied(),
                    wakeable: snap.wakeable.contains(&m.name),
                    seen: self.last_seen.get(&m.name).cloned(),
                    member: m.clone(),
                }
            })
            .collect();
        // A steady order, so a card is where it was a moment ago: this
        // device first, then by name. What was opened last is the
        // Command Palette's order, not the page's.
        rows.sort_by(|a, b| {
            b.me.cmp(&a.me).then_with(|| {
                a.member
                    .name
                    .to_lowercase()
                    .cmp(&b.member.name.to_lowercase())
            })
        });
        rows
    }

    pub fn fleet_page(&mut self, ui: &mut Ui) {
        let p = theme::palette(ui.ctx());
        let rows = self.rows();
        // Typing anywhere searches.
        if self.dialog.is_none() && !ui.ctx().egui_wants_keyboard_input() {
            let typed: String = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Text(t) => Some(t.clone()),
                        _ => None,
                    })
                    .collect()
            });
            if !typed.trim().is_empty() {
                self.search.push_str(&typed);
                self.focus_search = true;
            }
        }

        // The sections below count themselves: the line under the title
        // is only for what needs the person.
        let computers = rows.iter().filter(|r| r.openable()).count() as u32;
        let out: Vec<String> = rows
            .iter()
            .filter(|r| r.out_of_reach())
            .map(|r| r.member.name.clone())
            .collect();
        let offline = pace_client::offline_banner(out, computers);
        // The banner says it, when it is all of them.
        let attention = attention(&rows).filter(|_| offline.is_none());
        let add = self.fleet_menu.as_ref().map(|m| m.add.clone());
        let admin = self.snap.as_ref().is_some_and(|s| s.admin);
        widgets::page_head(ui, "Fleet", attention.as_deref(), |ui| {
            // As they read: the lock chip, Add, then the fleet's own menu.
            // Admin Unlock: the lock chip (brand/README.md, "Lock Chip"),
            // as the shared core words it. A desktop asks for the person at
            // the next change, so its Locked chip only explains.
            use pace_network::keystore;
            let chip = pace_client::kit::admin_lock_chip(
                admin,
                keystore::unlock_window() != keystore::UnlockWindow::AskEveryTime,
                keystore::is_unlocked(),
                keystore::unlock_remaining().map(|r| r.as_secs().div_ceil(60) as u32),
                false,
            );
            if let Some(chip) = chip {
                if widgets::lock_chip(ui, &chip) && !chip.locked {
                    keystore::lock_now();
                }
                if !chip.locked {
                    ui.ctx().request_repaint_after(Duration::from_secs(20));
                }
            }
            if let Some(add) = add
                && Button::primary(ADD_A_DEVICE)
                    .icon(Icon::Plus)
                    .disabled_because(!add.enabled, &add.why)
                    .show(ui)
                    .clicked()
            {
                self.start_entry(add.flow);
            }
            let more = IconButton::new(Icon::More, "More for Your Fleet").show(ui);
            widgets::menu(&more).show(|ui| self.fleet_menu(ui));
        });
        widgets::gap(ui, space::S6);
        self.fleet_notices(ui);
        if let Some(offline) = offline {
            let busy = self.reconnecting;
            let press = widgets::banner(
                ui,
                widgets::Tone::Attention,
                &offline.title,
                &offline.text,
                Some(if busy {
                    &offline.busy_action
                } else {
                    &offline.action
                }),
                false,
            );
            if press.button && !busy {
                self.reconnect_fleet();
            }
            widgets::gap(ui, space::S4);
        }
        self.sessions_list(ui);

        // Search, and how to show the fleet.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S2;
            let id = Id::unique("fleet-search");
            // As wide as the cards under it, less the group filter.
            let width = ui.available_width() - self.group_filter_width(ui);
            let r = widgets::search_field(ui, id, &mut self.search, "Type to find a device", width);
            if self.focus_search {
                r.request_focus();
                if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                    let end = egui::text::CCursor::new(self.search.chars().count());
                    state
                        .cursor
                        .set_char_range(Some(egui::text::CCursorRange::one(end)));
                    state.store(ui.ctx(), id);
                }
                self.focus_search = false;
            }
            if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
                self.search.clear();
                r.surrender_focus();
            }
            // Enter opens the first ready computer that matches.
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let q = self.search.trim().to_lowercase();
                if let Some(row) = rows
                    .iter()
                    .find(|r| r.opens() && r.member.name.to_lowercase().contains(&q))
                {
                    let member = row.member.clone();
                    self.open(&member);
                }
            }
            self.group_filter(ui);
        });
        widgets::gap(ui, space::S6);

        let query = self.search.trim().to_lowercase();
        let shown: Vec<&Row> = rows
            .iter()
            .filter(|r| {
                query.is_empty()
                    || r.member.name.to_lowercase().contains(&query)
                    || r.kind.word().to_lowercase().contains(&query)
                    || pace_client::FleetRole::of(&r.member)
                        .label()
                        .to_lowercase()
                        .contains(&query)
            })
            .collect();
        let (comp, dev): (Vec<&Row>, Vec<&Row>) = shown.iter().partition(|r| r.computer);
        // Both groups' cards one width: columns for the longer of them.
        let most = comp.len().max(dev.len());

        // One group chosen: its computers alone, with Connect All.
        if let Some(group) = self.shown_group(ui.ctx()) {
            let comp: Vec<&Row> = comp
                .into_iter()
                .filter(|r| Self::in_group(r, &group))
                .collect();
            self.group_head(ui, &group, &comp);
            if comp.is_empty() {
                widgets::sentence(ui, "No computer in this group has that name.");
            } else {
                self.grid(ui, &comp, comp.len());
            }
            return;
        }
        group_title(ui, "Computers", comp.len());
        if comp.is_empty() && query.is_empty() {
            let manages = self.snap.as_ref().is_some_and(|s| s.admin);
            let words = pace_client::empty_fleet_words(manages);
            if widgets::empty_state(
                ui,
                &words.title,
                &words.text,
                // Add is the page head's Primary, right above.
                None,
            ) {
                self.start_flow(pace_client::FlowKind::Add);
            }
        } else if comp.is_empty() {
            widgets::sentence(ui, "No computer has that name.");
        } else {
            self.grid(ui, &comp, most);
        }
        widgets::gap(ui, space::S6);
        group_title(ui, "Devices", dev.len());
        if dev.is_empty() {
            widgets::sentence(
                ui,
                if query.is_empty() {
                    "Phones, tablets and laptops that only open your computers."
                } else {
                    "No device has that name."
                },
            );
        } else {
            self.grid(ui, &dev, most);
        }
        // Single-device fleet: show a calm, inviting prompt card to add the
        // user's next device (phone, tablet, or second computer).
        if rows.len() <= 1 && query.is_empty() && self.snap.as_ref().is_some_and(|s| s.admin) {
            widgets::gap(ui, space::S6);
            widgets::card(ui.ctx()).show(ui, |ui| {
                // The button first, at the right, so the words wrap in
                // what it leaves and never run under it. Both hang from the
                // top: centered, the words were placed by the height they
                // were given (none), so they started at the button's middle.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if Button::secondary(ADD_A_DEVICE)
                        .icon(Icon::Plus)
                        .show(ui)
                        .clicked()
                    {
                        self.start_flow(pace_client::FlowKind::Add);
                    }
                    ui.add_space(space::S4);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing.y = space::S1;
                            widgets::text(ui, "Connect Your Next Device", Type::Heading, p.text);
                            widgets::text(
                                ui,
                                "Scan a QR code with your phone or tablet, or enter a code \
                                 from another computer to bring it into your fleet.",
                                Type::Small,
                                p.muted,
                            );
                        },
                    );
                });
            });
        }
        let _ = p;
    }

    /// The fleet's own menu, beside Add: what the fleet's key and its
    /// recovery code do from here.
    fn fleet_menu(&mut self, ui: &mut Ui) {
        let snap = self.snap.clone().unwrap_or_default();
        let mut chosen = None;
        // Make a Recovery Code while the fleet has none, else Use
        // Recovery Code.
        let recovery = self.fleet_menu.as_ref().map(|m| m.recovery.clone());
        if let Some(entry) = &recovery
            && widgets::menu_row(ui, MenuRow::new(&entry.label).icon(Icon::Key)).clicked()
        {
            chosen = Some(1);
        }
        // What stands between the fleet's key and anything running as
        // this account (`pace_network::keystore`): a passphrase, where the
        // system keeps no key for this program alone. A key that nothing
        // asks for is to be kept again.
        if let Some(standing) = snap.root_key {
            use pace_network::keystore::Presence;
            let label = match standing.presence {
                Presence::Passphrase => Some("Change the Passphrase…"),
                Presence::Unasked => Some("Protect the Fleet Key…"),
                Presence::System(_) => None,
            };
            if let Some(label) = label
                && widgets::menu_row(ui, MenuRow::new(label).icon(Icon::Lock)).clicked()
            {
                chosen = Some(2);
            }
        }
        // The shells kept running on the fleet's computers, to attach to
        // or end: also on the strip's New menu, once a tab is open.
        if widgets::menu_row(
            ui,
            MenuRow::new(&pace_client::running_words(None).row)
                .icon(Icon::List)
                .disabled_because(snap.host_only, HOST_ONLY_HERE),
        )
        .clicked()
        {
            chosen = Some(3);
        }
        // An invite to someone else's computer: no fleet is needed for it,
        // and none is changed by it.
        let guest = self.fleet_menu.as_ref().map(|m| m.guest.clone());
        if let Some(entry) = &guest
            && widgets::menu_row(ui, MenuRow::new(&entry.label).icon(Icon::ArrowRight)).clicked()
        {
            chosen = Some(4);
        }
        let keys = ["F1"];
        if widgets::menu_row(
            ui,
            MenuRow::new("Keyboard Shortcuts…")
                .icon(Icon::Help)
                .keys(&keys),
        )
        .clicked()
        {
            self.dialog = Some(Dialog::Shortcuts);
        }
        // Leaving is no way back: apart, last.
        widgets::menu_divider(ui);
        // A fleet of this computer alone loses nothing by it.
        let danger = self.device.as_ref().is_none_or(|d| d.leave_ask().danger);
        let leave = MenuRow::new("Leave the Fleet…").icon(Icon::Leave);
        if widgets::menu_row(
            ui,
            if danger { leave.danger() } else { leave }.disabled_because(
                self.busy.contains(&Action::LeaveFleet),
                "This computer is leaving the fleet.",
            ),
        )
        .clicked()
        {
            chosen = Some(5);
        }
        if let (Some(4), Some(entry)) = (chosen, guest) {
            return self.start_entry(entry.flow);
        }
        match (chosen, recovery) {
            (Some(1), Some(entry)) => self.start_entry(entry.flow),
            (Some(2), _) => self.start(Action::ProtectKey, ops::protect_key),
            (Some(3), _) => self.open_kept_shells(),
            (Some(5), _) => self.dialog = Some(Dialog::LeaveFleet),
            _ => return,
        }
        ui.close();
    }

    /// What the Fleet page says for as long as it is true: that this
    /// device is no longer an admin device, or that nothing gets the fleet
    /// back if it is lost. One that can be put away stays away.
    fn fleet_notices(&mut self, ui: &mut Ui) {
        for notice in self.fleet_notices.clone() {
            if notice
                .dismiss_as
                .as_ref()
                .is_some_and(|name| self.settings.ignored_checks.contains(name))
            {
                continue;
            }
            let press = widgets::banner(
                ui,
                match notice.tone {
                    pace_client::flow::Tone::Danger => widgets::Tone::Failed,
                    pace_client::flow::Tone::Good => widgets::Tone::Done,
                    _ => widgets::Tone::Attention,
                },
                &notice.title,
                &notice.text,
                notice.action.as_ref().map(|a| a.label.as_str()),
                notice.dismiss_as.is_some(),
            );
            if let (true, Some(action)) = (press.button, notice.action) {
                self.start_entry(action.flow);
            }
            if let (true, Some(name)) = (press.dismissed, notice.dismiss_as) {
                self.settings.ignored_checks.insert(name);
                self.save_settings();
            }
            widgets::gap(ui, space::S4);
        }
    }

    fn grid(&mut self, ui: &mut Ui, rows: &[&Row], most: usize) {
        let gap = theme::density(ui.ctx()).gap;
        let width = ui.available_width();
        // As many columns as fit, but no more than the cards need (two at
        // least): two cards fill the column's width rather than two
        // thirds of it.
        let fit = ((width + gap) / (260.0 + gap)).floor().clamp(1.0, 4.0) as usize;
        let columns = fit.min(most.max(2));
        let card_w = (width - gap * (columns as f32 - 1.0)) / columns as f32;
        let lines = rows.len().div_ceil(columns);
        // A computer added fades in at its place, and the cards after it
        // slide to make room, or close over one removed (brand/README.md,
        // "Motion"). The grid's own top left is where they are measured
        // from, so a scroll moves them at once.
        let origin = ui.cursor().min;
        let (new, moving) = theme::list_changes(
            ui.ctx(),
            Id::unique(("fleet-grid", rows.first().is_some_and(|r| r.computer))),
            rows.iter().map(|r| r.member.name.clone()).collect(),
        );
        let mut new = new.into_iter();
        for (n, chunk) in rows.chunks(columns).enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for row in chunk {
                    let motion = Placed {
                        origin,
                        moving,
                        new: new.next().unwrap_or(false),
                    };
                    self.card(ui, row, card_w, motion);
                }
            });
            if n + 1 < lines {
                widgets::gap(ui, gap);
            }
        }
    }

    /// A machine as a card: its glyph, its name, one line of what it is,
    /// one status; its menu at the top right.
    fn card(&mut self, ui: &mut Ui, row: &Row, width: f32, motion: Placed) {
        let ctx = ui.ctx().clone();
        let pad = theme::density(&ctx).card_padding;
        let status_h = theme::line(&ctx, Type::Status);
        let height = pad * 2.0 + widgets::GLYPH + space::S3 + status_h;
        let (slot, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let id = Id::unique(("card", &row.member.name));
        let rect = theme::slide(&ctx, id, motion.origin, slot, motion.moving);
        let shown = theme::arrive(&ctx, id.with("in"), motion.new);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(rect));
        ui.multiply_opacity(shown);
        let p = theme::palette(ui.ctx());
        let response = ui.interact(rect, id, Sense::click());
        // What the person called it; its name in the fleet opens it.
        let name = row.member.shown();
        let (lamp, word) = row.shown(false);
        let word = word.as_str();
        // What a click does now, when it opens something.
        let opens = match row.status {
            _ if self.terminal_first(row) => Some((Icon::Terminal, "Open Terminal")),
            _ if row.barred => None,
            s if s.answers() && row.openable() => Some((Icon::ArrowRight, "Open")),
            s if s.in_session() && row.openable() => Some((Icon::Focus, "Show")),
            _ if row.can_wake() => Some((Icon::Power, "Wake")),
            _ => None,
        };
        response.widget_info(|| {
            let label = match opens {
                Some((_, verb)) if word.is_empty() => format!("{verb} {name}"),
                Some((_, verb)) => format!("{verb} {name}, {word}"),
                None if word.is_empty() => name.to_string(),
                None => format!("{name}, {word}"),
            };
            let words = pace_client::role_words(pace_client::FleetRole::of(&row.member));
            let label = if words.badge {
                format!("{label}, {}", words.label)
            } else {
                label
            };
            egui::WidgetInfo::labeled(egui::Role::Button, true, label)
        });
        widgets::paint_card(ui, rect, &response, row.openable() && !row.barred);
        let inner = rect.shrink(pad);
        let glyph = Rect::from_min_size(inner.min, Vec2::splat(widgets::GLYPH));
        widgets::paint_device_glyph(ui, glyph, row.kind);
        let buttons = size::ICON_BUTTON + space::S1;
        let text_x = glyph.right() + space::S3;
        let text_w = (inner.right() - text_x - buttons).max(40.0);
        let title = widgets::elided(ui, name, Type::Heading, p.text, text_w);
        let name_h = title.size().y;
        // The menu button sits this far in from the card's right, on the
        // name's line; the arrow below takes the same column.
        let menu_inset = pad - space::S2;
        let line_y = glyph.top() + name_h + space::S0_5;
        ui.painter()
            .galley(pos2(text_x, glyph.top()), title, p.text);
        // Muted, always: the status carries a warning.
        // What sets its role apart from the others' leads the line.
        let role = pace_client::FleetRole::of(&row.member);
        let line_mid = pos2(text_x, line_y + theme::line(&ctx, Type::Small) / 2.0);
        let badge_w = widgets::role_badge(ui, line_mid, role, true);
        let line_x = text_x + badge_w + if badge_w > 0.0 { space::S2 } else { 0.0 };
        let line = fitted_line(ui, &card_line(row), inner.right() - line_x);
        let sub = widgets::elided(ui, &line, Type::Small, p.muted, inner.right() - line_x);
        ui.painter().galley(pos2(line_x, line_y), sub, p.muted);
        // A card that opens on a click says so: an arrow at the end of its
        // status line, plus subtle hover quick actions (Terminal & Files) on
        // Ready computers. Compute hover state before painting status so long
        // status text elides cleanly instead of colliding with quick actions.
        let mut quick_action = None;
        let cy = inner.bottom() - status_h / 2.0;
        let arrow = Rect::from_center_size(
            pos2(rect.right() - menu_inset - size::ICON_BUTTON / 2.0, cy),
            Vec2::splat(size::ICON),
        );
        let can_ssh =
            opens.is_some() && row.openable() && row.status.answers() && row.ssh != Some(None);
        let files_rect = Rect::from_center_size(
            pos2(arrow.left() - space::S3 - size::ICON_BUTTON / 2.0, cy),
            Vec2::splat(size::ICON_BUTTON),
        );
        let term_rect = Rect::from_center_size(
            pos2(files_rect.left() - space::S1 - size::ICON_BUTTON / 2.0, cy),
            Vec2::splat(size::ICON_BUTTON),
        );
        let any_hover = opens.is_some()
            && (response.hovered()
                || response.has_focus()
                || (can_ssh
                    && (ui.rect_contains_pointer(term_rect)
                        || ui.rect_contains_pointer(files_rect))));
        let shown = if opens.is_some() {
            theme::animate(&ctx, id.with("opens"), any_hover, theme::Motion::State)
        } else {
            0.0
        };
        let quick_sense = if any_hover {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (term_resp, files_resp) = if can_ssh && shown > 0.0 {
            (
                Some(ui.interact(term_rect, id.with("quick-term"), quick_sense)),
                Some(ui.interact(files_rect, id.with("quick-files"), quick_sense)),
            )
        } else {
            (None, None)
        };
        let status_right = if can_ssh && shown > 0.0 {
            term_rect.left() - space::S2
        } else if opens.is_some() {
            arrow.left() - space::S2
        } else {
            inner.right()
        };
        let status_max_w = (status_right - inner.left() - size::LAMP - space::S2).max(40.0);
        // A status with nothing honest to say draws nothing, lamp included.
        if !word.is_empty() {
            let g = widgets::elided(ui, word, Type::Status, p.text, status_max_w);
            widgets::paint_status(ui, Some(id), pos2(inner.left(), cy), lamp, g);
        }
        if let Some((icon, verb)) = opens {
            widgets::draw_icon(
                ui.painter(),
                icon,
                arrow,
                widgets::lerp_color(p.muted, p.text, shown),
            );
            if shown > 0.0 {
                if let (Some(tr), Some(fr)) = (&term_resp, &files_resp) {
                    let mut faded = ui.new_child(egui::UiBuilder::new());
                    faded.multiply_opacity(shown);
                    IconButton::new(Icon::Terminal, &format!("Open Terminal on {name}"))
                        .paint(&faded, term_rect, tr);
                    IconButton::new(Icon::Folder, &format!("Browse Files on {name}"))
                        .paint(&faded, files_rect, fr);
                    if any_hover && tr.clicked() {
                        quick_action = Some(MenuAction::Terminal);
                    } else if any_hover && fr.clicked() {
                        quick_action = Some(MenuAction::Files);
                    }
                } else if !can_ssh {
                    let color = p.text.gamma_multiply(shown);
                    let g = widgets::galley(ui, verb, Type::Status, color);
                    let at = pos2(arrow.left() - space::S2 - g.size().x, cy - g.size().y / 2.0);
                    ui.painter().galley(at, g, color);
                }
            }
        }

        // The menu, at the top right.
        let menu_rect = Rect::from_min_size(
            pos2(
                rect.right() - menu_inset - size::ICON_BUTTON,
                glyph.top() + name_h / 2.0 - size::ICON_BUTTON / 2.0,
            ),
            Vec2::splat(size::ICON_BUTTON),
        );
        let more = ui.interact(menu_rect, id.with("menu"), Sense::click());
        IconButton::new(Icon::More, &format!("More for {name}")).paint(ui, menu_rect, &more);
        let mut action = quick_action;
        widgets::menu(&more).show(|ui| {
            if let Some(a) = widgets::menu_fits(ui, menu_rect, |ui| self.menu(ui, row)) {
                action = Some(a);
            }
        });
        widgets::context_menu(&response).show(|ui| action = action.take().or(self.menu(ui, row)));
        if action.is_none() && response.clicked() {
            action = self.click_action(row);
        }
        if response.has_focus() && row.openable() && !row.barred {
            let (enter, shift) = ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift));
            if enter && shift && row.ssh != Some(None) && !row.out_of_reach() {
                action = Some(MenuAction::Terminal);
            }
        }
        self.act(ui, row, action);
    }

    /// Whether a click opens a terminal on this machine rather than its
    /// screen: the person chose so for it, and SSH is not off there.
    fn terminal_first(&self, row: &Row) -> bool {
        row.openable()
            && !row.barred
            && row.ssh != Some(None)
            && !row.out_of_reach()
            && self.settings.terminal_first.contains(&row.member.name)
    }

    /// What a click on a machine does: open it when it can be.
    fn click_action(&mut self, row: &Row) -> Option<MenuAction> {
        let name = row.member.shown();
        if self.terminal_first(row) {
            return Some(MenuAction::Terminal);
        }
        if row.barred {
            if row.openable() {
                self.not_from_here();
            }
            return None;
        }
        match row.status {
            s if s.answers() => Some(MenuAction::Open),
            s if s.in_session() => Some(MenuAction::Focus),
            _ if row.can_wake() => Some(MenuAction::Wake),
            Status::Waking => None,
            _ if row.me || !row.computer => None,
            status => {
                let detail = match status {
                    Status::Offline => format!(
                        "Tailscale says {name} is offline. Turn it on, or check its Tailscale."
                    ),
                    Status::Checking => format!("Still checking whether {name} answers."),
                    Status::Unknown => format!("{name} isn't answering. Check that it's on."),
                    _ => format!(
                        "{name} is on your tailnet but isn't sharing its screen. On it, open Pace \
                         Remote and turn on Share This Computer.{}",
                        row.why
                            .as_ref()
                            .map(|w| format!(" It says: {}", ops::sentence(&plain(w))))
                            .unwrap_or_default()
                    ),
                };
                self.fail(ops::Problem::new(format!("{name} isn't ready"), detail));
                None
            }
        }
    }

    fn act(&mut self, ui: &Ui, row: &Row, action: Option<MenuAction>) {
        let name = &row.member.name;
        match action {
            Some(MenuAction::Open) => self.open(&row.member),
            Some(MenuAction::SecondScreen) => self.open_second_screen(&row.member),
            Some(MenuAction::Focus) => self.focus_session(name),
            Some(MenuAction::CopyAddress) => {
                if let Some(address) = &row.member.address {
                    ui.ctx().copy_text(address.clone());
                    self.notify(
                        "Copied",
                        format!("{}'s address is on the clipboard.", row.member.shown()),
                    );
                }
            }
            Some(MenuAction::SetAddress) => {
                self.dialog = Some(Dialog::SetAddress {
                    member: name.clone(),
                    address: String::new(),
                    error: None,
                });
            }
            Some(MenuAction::Flow(kind)) => self.start_entry(kind),
            Some(MenuAction::Disconnect) => self.disconnect(name),
            Some(MenuAction::Terminal) => self.terminal(name, row.ssh.flatten()),
            Some(MenuAction::Files) => self.open_files_tab(
                name,
                row.ssh.flatten().unwrap_or(pace_ssh::DEFAULT_PORT),
                crate::files::Start::Home,
            ),
            Some(MenuAction::SystemTerminal) => self.system_terminal(name, row.ssh.flatten()),
            Some(MenuAction::TerminalFirst) => {
                if !self.settings.terminal_first.remove(name) {
                    self.settings.terminal_first.insert(name.clone());
                }
                self.save_settings();
            }
            Some(MenuAction::Wake) => self.start_quiet(pace_client::FlowKind::Wake {
                computer: name.clone(),
            }),
            None => {}
        }
    }

    /// A shell on `name`, in a tab.
    pub fn terminal(&mut self, name: &str, port: Option<u16>) {
        self.open_terminal_tab(name, port);
    }

    /// `pace ssh` in the system's own terminal program, for people who
    /// keep their own.
    pub fn system_terminal(&mut self, name: &str, port: Option<u16>) {
        if self.not_from_here() {
            return;
        }
        match ops::open_terminal(&self.env, name, port.unwrap_or(pace_ssh::DEFAULT_PORT)) {
            Ok(message) => self.notify(
                format!("Opening a terminal on {}", self.shown_of(name)),
                message,
            ),
            Err(p) => self.fail(p),
        }
    }

    fn menu(&mut self, ui: &mut Ui, row: &Row) -> Option<MenuAction> {
        let mut action = None;
        let mut entries = None;
        let mut terminal_setting = false;
        // Open in System Terminal and Copy SSH Command, for More: whether
        // they are disabled, why, and whether the command is offered.
        let mut shell: Option<(bool, String, bool)> = None;
        let name = &row.member.name;
        let cmd = widgets::command_key();
        if row.openable() {
            let ready = row.opens();
            let terminal_first = self.terminal_first(row);
            let gone = row.out_of_reach() || row.barred;
            let not_ready = if gone {
                row.out_of_reach_words()
            } else {
                "It isn't ready to open.".to_owned()
            };
            if row.status.in_session() {
                if widgets::menu_row(ui, MenuRow::new("Show").icon(Icon::Focus)).clicked() {
                    action = Some(MenuAction::Focus);
                }
            } else if widgets::menu_row(
                ui,
                MenuRow::new(if terminal_first {
                    "Open Screen"
                } else {
                    "Open"
                })
                .icon(Icon::ArrowRight)
                .keys(if terminal_first { &[] } else { &["Enter"] })
                .disabled_because(!ready, &not_ready),
            )
            .clicked()
            {
                action = Some(MenuAction::Open);
            }
            if !row.status.in_session() {
                let second = widgets::menu_row(
                    ui,
                    MenuRow::new(pace_client::monitors::SECOND_SCREEN)
                        .icon(Icon::AddScreen)
                        .disabled_because(!ready, &not_ready),
                );
                // What it does, on hover: a menu's rows stay one line.
                if ready {
                    widgets::tooltip_right(ui, &second, pace_client::monitors::SECOND_SCREEN_HINT);
                }
                if second.clicked() {
                    action = Some(MenuAction::SecondScreen);
                }
            }
            let awake = matches!(
                row.status,
                Status::Ready | Status::InUse | Status::NotSharing
            ) || row.status.in_session();
            // What the fleet's flows offer for it: Wake here, the rest
            // further down.
            entries = self
                .device
                .as_ref()
                .and_then(|d| d.member_menu(name.clone(), awake, row.status == Status::Waking));
            // Wake only while it sleeps; when it can't be woken, why, under
            // the row rather than only on hover.
            if let Some(wake) = entries.as_ref().and_then(|e| e.wake.as_ref())
                && !awake
            {
                if widgets::menu_row(
                    ui,
                    MenuRow::new(&wake.label)
                        .icon(Icon::Power)
                        .disabled_because(!wake.enabled, &wake.why),
                )
                .clicked()
                {
                    action = Some(MenuAction::Flow(wake.flow.clone()));
                }
                if !wake.enabled && !wake.why.is_empty() {
                    widgets::menu_hint(ui, &wake.why);
                }
            }
            let off = row.ssh == Some(None);
            let why = if gone {
                row.out_of_reach_words()
            } else {
                format!(
                    "{} has SSH turned off. Turn it on there, in This Computer.",
                    row.member.shown()
                )
            };
            if widgets::menu_row(
                ui,
                MenuRow::new("Open Terminal")
                    .icon(Icon::Terminal)
                    .keys(if terminal_first {
                        &["Enter"]
                    } else {
                        &["Shift", "Enter"]
                    })
                    .disabled_because(off || gone, &why),
            )
            .clicked()
            {
                action = Some(MenuAction::Terminal);
            }
            terminal_setting = !off;
            if widgets::menu_row(
                ui,
                MenuRow::new("Browse Files")
                    .icon(Icon::Folder)
                    .disabled_because(off || gone, &why),
            )
            .clicked()
            {
                action = Some(MenuAction::Files);
            }
            // The rest of what reaches its shell waits under More.
            shell = Some((off || gone, why, !off && row.computer));
        }
        if row.status.in_session()
            && widgets::menu_row(ui, MenuRow::new("Disconnect").icon(Icon::Leave)).clicked()
        {
            action = Some(MenuAction::Disconnect);
        }
        let _ = cmd;
        let entries = entries.or_else(|| {
            self.device
                .as_ref()
                .and_then(|d| d.member_menu(name.clone(), true, false))
        });
        if let Some(entries) = entries {
            // What devices did on it, from its own log.
            if let Some(entry) = &entries.activity
                && widgets::menu_row(
                    ui,
                    MenuRow::new(&entry.label)
                        .icon(Icon::List)
                        .disabled_because(!entry.enabled, &entry.why),
                )
                .clicked()
            {
                action = Some(MenuAction::Flow(entry.flow.clone()));
            }
            // Someone outside the fleet, let in to this one computer.
            if let Some(entry) = &entries.guest
                && widgets::menu_row(
                    ui,
                    MenuRow::new(&entry.label)
                        .icon(Icon::Link)
                        .disabled_because(!entry.enabled, &entry.why),
                )
                .clicked()
            {
                action = Some(MenuAction::Flow(entry.flow.clone()));
            }
            // Everything else about it, one row down, so the menu stays
            // short enough to read at a glance in a small window: its
            // shell from elsewhere, its address, who may use it, its
            // groups and what a click on its card does.
            // A device's menu is short already: there they stay in it.
            widgets::menu_divider(ui);
            let rest = |ui: &mut Ui| {
                let mut chosen = None;
                if let Some((disabled, why, command)) = &shell {
                    if widgets::menu_row(
                        ui,
                        MenuRow::new("Open in System Terminal")
                            .icon(Icon::External)
                            .disabled_because(*disabled, why),
                    )
                    .clicked()
                    {
                        chosen = Some(MenuAction::SystemTerminal);
                    }
                    // The one command that reaches it from any terminal here.
                    if *command {
                        let ready = self
                            .snap
                            .as_ref()
                            .is_some_and(|s| s.ssh_ready.contains(name));
                        let command = if ready {
                            format!("ssh {name}")
                        } else {
                            format!("pace ssh {name}")
                        };
                        let shown = row.member.shown();
                        let why = if ready {
                            format!(
                                "Reaches {shown} from any terminal on this device; scp, rsync \
                                 and git take its name too:"
                            )
                        } else {
                            format!("Reaches {shown} from a terminal on this device:")
                        };
                        widgets::menu_command(
                            ui,
                            Id::unique(("ssh-command", name)),
                            "Copy SSH Command",
                            &command,
                            &why,
                        );
                    }
                }
                if row.member.address.is_some()
                    && widgets::menu_row(ui, MenuRow::new("Copy Address").icon(Icon::Copy))
                        .clicked()
                {
                    chosen = Some(MenuAction::CopyAddress);
                }
                // Where this device reaches it, when the roster's address
                // does not lead there from here.
                if row.computer
                    && !row.me
                    && self.device.is_some()
                    && widgets::menu_row(ui, MenuRow::new("Set Address…").icon(Icon::Pencil))
                        .clicked()
                {
                    chosen = Some(MenuAction::SetAddress);
                }
                // Device Access (admin device status and capabilities).
                if let Some(entry) = &entries.admin
                    && widgets::menu_row(
                        ui,
                        MenuRow::new(&entry.label)
                            .icon(Icon::Shield)
                            .disabled_because(!entry.enabled, &entry.why),
                    )
                    .clicked()
                {
                    chosen = Some(MenuAction::Flow(entry.flow.clone()));
                }
                if let Some(kind) = Self::groups_menu(ui, &entries) {
                    chosen = Some(MenuAction::Flow(kind));
                }
                // A setting, not an act: a checkable row, after the rows
                // that act (the kit's Menu).
                if terminal_setting {
                    widgets::menu_divider(ui);
                    if widgets::menu_row(
                        ui,
                        MenuRow::new("Open the Terminal on Click")
                            .toggle(self.settings.terminal_first.contains(name)),
                    )
                    .clicked()
                    {
                        chosen = Some(MenuAction::TerminalFirst);
                    }
                }
                chosen
            };
            let chosen = if row.computer {
                let more = widgets::menu_row(ui, MenuRow::new("More").icon(Icon::More).more());
                widgets::submenu(ui, &more, rest).flatten()
            } else {
                rest(ui)
            };
            if chosen.is_some() {
                action = chosen;
            }
            widgets::menu_divider(ui);
            let entry = &entries.rename;
            if widgets::menu_row(
                ui,
                MenuRow::new(&entry.label)
                    .icon(Icon::Pencil)
                    .disabled_because(!entry.enabled, &entry.why),
            )
            .clicked()
            {
                action = Some(MenuAction::Flow(entry.flow.clone()));
            }
            let entry = &entries.remove;
            if widgets::menu_row(
                ui,
                MenuRow::new(&entry.label)
                    .icon(Icon::Close)
                    .danger()
                    .disabled_because(!entry.enabled, &entry.why),
            )
            .clicked()
            {
                action = Some(MenuAction::Flow(entry.flow.clone()));
            }
        }
        if action.is_some() {
            ui.close();
        }
        action
    }

    /// Whether this computer is host only, so what was asked for opens
    /// nothing; the person is told.
    pub(crate) fn not_from_here(&mut self) -> bool {
        let barred = self.snap.as_ref().is_some_and(|s| s.host_only);
        if barred {
            self.fail(ops::Problem::new(
                "This computer is host only",
                "Your other devices can open it, and it can't open them. An admin device can change \
                 that in this computer's Device Access.",
            ));
        }
        barred
    }

    /// Opens `member`'s screen in a tab of the app's window, and shows it.
    pub fn open(&mut self, member: &Member) {
        self.open_as(member, false);
    }

    /// Opens `member` in a tab, beside whichever devices have it open;
    /// with `take_over`, ending their sessions (only ever from the
    /// person's own Disconnect Others).
    pub fn open_as(&mut self, member: &Member, take_over: bool) {
        for slot in [&mut self.in_use, &mut self.taken_over] {
            if slot.as_ref().is_some_and(|(m, _)| *m == member.name) {
                *slot = None;
            }
        }
        if let Some(index) = self.open_screen(member, take_over) {
            self.work.selected = index;
            self.work.open = true;
            self.work.focus_next = true;
        }
    }

    /// Opens `member` with this device as a second screen beside its own,
    /// for someone sitting at it.
    pub fn open_second_screen(&mut self, member: &Member) {
        if let Some(index) = self.open_screen_as(member, false, true, false) {
            self.work.selected = index;
            self.work.open = true;
            self.work.focus_next = true;
        }
    }

    /// Opens `member`'s screen in a window of its own (`pace-viewer`), with
    /// what its tab had on (`carried`): Pop Out. The session it had in a
    /// tab has been closed by then.
    pub fn open_window_carrying(
        &mut self,
        member: &Member,
        take_over: bool,
        carried: Option<ops::Carried>,
    ) {
        let Some(address) = member.address.clone() else {
            return;
        };
        if self.not_from_here() {
            return;
        }
        match self.sessions.get(&member.name) {
            // Its window says why it ended until it is closed: that one
            // goes, and a new session starts.
            Some(s) if s.state.over() => s.stop.notify_one(),
            Some(_) => {
                self.focus_session(&member.name);
                return;
            }
            None => {}
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let stop = std::sync::Arc::new(tokio::sync::Notify::new());
        let focus = std::sync::Arc::new(tokio::sync::Notify::new());
        self.sessions.insert(
            member.name.clone(),
            crate::app::Session {
                id,
                started: std::time::Instant::now(),
                state: ops::SessionState::Connecting,
                live_since: None,
                meter: None,
                stop: stop.clone(),
                focus: focus.clone(),
            },
        );
        if self
            .last_ending
            .as_ref()
            .is_some_and(|(m, _)| *m == member.name)
        {
            self.last_ending = None;
        }
        self.settings
            .opened
            .insert(member.name.clone(), pace_cli::now_secs());
        self.save_settings();
        let open = Open {
            member: member.name.clone(),
            take_over,
            id,
            address,
            clipboard: carried.map_or(self.settings.share_clipboard, |c| c.clipboard),
            codec: self.settings.video_codec,
            carried: carried.unwrap_or_default(),
            at: self.window_middle,
            stop,
            focus,
        };
        let env = self.env.clone();
        self.spawn(ops::open(env, open));
    }

    /// Shows the session: its tab, or its own window raised.
    pub fn focus_session(&mut self, name: &str) {
        if let Some(index) = self.work.screen_of(name) {
            self.work.selected = index;
            self.work.open = true;
            self.work.focus_next = true;
        } else if let Some(session) = self.sessions.get(name) {
            session.focus.notify_one();
        }
    }

    /// Back to Pace Remote: a screen in a window of its own comes back to
    /// a tab. Its window closes first, and says goodbye to the computer.
    pub fn bring_back(&mut self, name: &str) {
        if let Some(session) = self.sessions.remove(name) {
            session.stop.notify_one();
        }
        if let Some(member) = self.member(name) {
            self.open(&member);
        }
    }

    pub fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut keep = true;
        // A flow's work is running: its dialog stays until it ends.
        let busy = match &mut dialog {
            Dialog::Flow(walk) => walk.screen().busy,
            _ => false,
        };
        let wide = match &mut dialog {
            Dialog::Flow(walk) => walk
                .screen()
                .blocks
                .iter()
                .any(|b| matches!(b, pace_client::Block::Activity { .. })),
            Dialog::KeptShells
            | Dialog::Shortcuts
            | Dialog::Acknowledgements
            | Dialog::QuickLook { .. } => true,
            _ => false,
        };
        let id = match &dialog {
            Dialog::Flow(walk) => Id::unique(("flow", std::sync::Arc::as_ptr(&walk.flow))),
            other => Id::unique(("dialog", std::mem::discriminant(other))),
        };
        if matches!(dialog, Dialog::Palette { .. }) {
            widgets::dialog_shrinks(ctx, id);
        }
        let modal = widgets::dialog(ctx, id, wide, |ui| {
            keep = match &mut dialog {
                Dialog::Flow(walk) => {
                    let keep = walk.dialog(ui);
                    if walk.take_reshaped() {
                        widgets::dialog_reset(ui.ctx(), id);
                    }
                    keep
                }
                Dialog::Palette {
                    query,
                    selected,
                    focused,
                } => self.palette_dialog(ui, query, selected, focused),
                Dialog::DeleteFiles { tab, items } => self.delete_files_dialog(ui, *tab, items),
                Dialog::KeptShells => self.kept_shells_dialog(ui),
                Dialog::Shortcuts => self.shortcuts_dialog(ui),
                Dialog::Acknowledgements => self.acknowledgements_dialog(ui),
                Dialog::SetAddress {
                    member,
                    address,
                    error,
                } => self.set_address_dialog(ui, member, address, error),
                Dialog::LeaveFleet => self.leave_fleet_dialog(ui),
                Dialog::ConfirmClose { quit } => {
                    let quit = *quit;
                    self.confirm_close_dialog(ui, quit)
                }
                Dialog::RenameShell { tab, name } => self.rename_shell_dialog(ui, *tab, name),
                Dialog::QuickLook { tab, path, texture } => {
                    self.quick_look_dialog(ui, *tab, path, texture)
                }
                Dialog::Clash { job, all } => self.clash_dialog(ui, job, all),
                Dialog::Upload(d) => self.upload_dialog(ui, d),
                Dialog::SaveTo(d) => self.save_to_dialog(ui, d),
            };
        });
        // A dialog someone types in closes by Escape or Cancel alone: a
        // stray click outside it never throws away what was typed (an
        // invite link pasted, a name).
        let types_in = matches!(
            dialog,
            Dialog::Flow(_) | Dialog::SetAddress { .. } | Dialog::RenameShell { .. }
        );
        let closes = if types_in {
            modal.is_top_modal
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        } else {
            modal.should_close()
        };
        if closes && !busy {
            keep = false;
            // Esc on a name that is already there stops its transfer, as
            // Cancel does: nothing more is changed.
            if let Dialog::Clash { job, .. } = &dialog
                && job.clash.locked().is_some()
            {
                job.cancel();
            }
        }
        // A dialog a tab opened gives the keyboard back to the tab when it
        // closes.
        if !keep
            && matches!(
                dialog,
                Dialog::DeleteFiles { .. }
                    | Dialog::QuickLook { .. }
                    | Dialog::Clash { .. }
                    | Dialog::KeptShells
                    | Dialog::Shortcuts
                    | Dialog::RenameShell { .. }
                    | Dialog::Upload(_)
                    | Dialog::SaveTo(_)
            )
        {
            self.work.focus_next = self.work.open && !self.work.tabs.is_empty();
        }
        match dialog {
            // A flow's last effects (its notice, the fleet to read again)
            // are taken before it is let go; closing it stops what it
            // waited for.
            Dialog::Flow(walk) if !keep => {
                for effect in walk.flow.take_effects() {
                    self.effect(ctx, effect);
                }
                self.let_go_flow(walk);
            }
            // Something the dialog started took its place.
            dialog if keep && self.dialog.is_none() => self.dialog = Some(dialog),
            Dialog::Flow(walk) => self.let_go_flow(walk),
            _ => {}
        }
    }
}

/// The dialog over a page outside a fleet (first run, Removed From Your
/// Fleet), where the pages draw no dialogs: Use Recovery Code, and a new
/// fleet's recovery code.
impl App {
    pub fn recovery_outside_fleet(&mut self, ctx: &egui::Context) {
        if matches!(self.dialog, Some(Dialog::Flow(_))) {
            self.dialogs(ctx);
        }
    }
}

#[derive(Clone)]
enum MenuAction {
    Open,
    /// Open it with this device as a second screen beside its own.
    SecondScreen,
    Focus,
    Disconnect,
    Terminal,
    Files,
    SystemTerminal,
    CopyAddress,
    /// Where this device reaches it: Set Address.
    SetAddress,
    /// A click opens a terminal on it, or its screen again.
    TerminalFirst,
    /// A click on a sleeping computer that can be woken.
    Wake,
    /// One of the fleet's flows: Wake, Make Admin, Recent Activity, a
    /// group, Remove.
    Flow(pace_client::FlowKind),
}

/// Whether `version` is older than this app's: a computer that would
/// gain from an update.
fn behind(version: &str) -> bool {
    match (
        semver::Version::parse(version),
        semver::Version::parse(pace_update::VERSION),
    ) {
        (Ok(theirs), Ok(ours)) => theirs < ours,
        _ => false,
    }
}

/// As many of a card line's parts as fit its width, whole: a narrow card
/// drops the last ones rather than cut "Admin Device" in the middle. The
/// parts come in the order they matter.
fn fitted_line(ui: &Ui, line: &str, width: f32) -> String {
    let p = theme::palette(ui.ctx());
    let mut parts: Vec<&str> = line.split(" · ").collect();
    while parts.len() > 1 {
        let joined = parts.join(" · ");
        if widgets::galley(ui, &joined, Type::Small, p.muted).size().x <= width {
            return joined;
        }
        parts.pop();
    }
    parts.concat()
}

/// The line under a card's name: what it is, then its version, or what
/// will need attention (the status says that it does).
fn card_line(row: &Row) -> String {
    let os = row.os.as_deref().map(os_words);
    let what = match (os, row.kind) {
        (Some(os), DeviceKind::Phone | DeviceKind::Tablet) => {
            format!("{} on {os}", row.kind.word())
        }
        (Some(os), kind) => format!("{os} {}", kind.word().to_lowercase()),
        (None, kind) => kind.word().to_owned(),
    };
    let mut parts = Vec::new();
    // How old it is comes first, so a narrow card keeps it.
    if let Some(seen) = row.stale() {
        parts.push(pace_client::last_seen_words(seen.at));
    }
    // What it last said stays while it can't say it now, as through a
    // session reconnecting.
    let known = row.seen.as_ref().filter(|_| !row.status.answers());
    parts.push(what);
    if !row.way.is_empty() {
        parts.push(row.way.clone());
    }
    if let Some(days) = row.expires_in.filter(|d| *d <= 30) {
        let words = match days {
            d if d < 0 => "Tailscale key expired".to_owned(),
            0 => "Tailscale key expires today".to_owned(),
            1 => "Tailscale key expires in 1 day".to_owned(),
            d => format!("Tailscale key expires in {d} days"),
        };
        parts.push(words);
        return pace_protocol::text::sentence_start(&parts.join(" · "));
    }
    let ssh = row
        .ssh
        .or(known.filter(|s| s.ssh_known).map(|s| s.ssh_port));
    if ssh == Some(None) && row.openable() {
        parts.push("SSH off".to_owned());
    }
    if row.older() {
        parts.push("update available".to_owned());
    } else if let Some(v) = row
        .version
        .as_ref()
        .or(known.and_then(|s| s.version.as_ref()))
        .filter(|_| row.openable())
    {
        parts.push(v.clone());
    }
    pace_protocol::text::sentence_start(&parts.join(" · "))
}

/// What needs the person on Your Fleet, if anything: the computers that
/// cannot be opened now, one by name and why, several by count. Nothing
/// when every computer is as it should be (or still being checked or
/// woken): the sections below already count what is there.
fn attention(rows: &[Row]) -> Option<String> {
    let stuck: Vec<&Row> = rows
        .iter()
        .filter(|r| r.openable())
        .filter(|r| {
            matches!(
                r.status,
                Status::Offline | Status::Unknown | Status::NotSharing
            )
        })
        .collect();
    match stuck.as_slice() {
        [] => None,
        [one] => {
            let name = one.member.shown();
            Some(match one.status {
                Status::Offline => format!("{name} is offline"),
                Status::NotSharing => format!("{name} isn't sharing its screen"),
                _ => format!("{name} isn't answering"),
            })
        }
        several => Some(format!("{} computers can't be opened now", several.len())),
    }
}

/// The other devices that have a computer open, by the roster's names,
/// as its host said: every one but this device (`me`).
fn open_elsewhere(probe: &ops::Probe, me: Option<&str>) -> Vec<String> {
    probe
        .services
        .iter()
        .flat_map(|s| &s.viewers)
        .take(pace_protocol::control::MAX_VIEWERS)
        // A peer's words: plain text, cut short.
        .map(|n| pace_protocol::text::shown_within(n, 64).into_owned())
        .filter(|n| !n.is_empty() && Some(n.as_str()) != me)
        .collect()
}

/// The guests watching it, by the names they gave: strangers' words, as
/// plain text.
fn watching(probe: &ops::Probe) -> Vec<String> {
    probe
        .services
        .iter()
        .flat_map(|s| &s.guests)
        .take(pace_protocol::control::MAX_VIEWERS)
        .map(|n| pace_protocol::guest::shown_name(n))
        .collect()
}

fn group_title(ui: &mut Ui, title: &str, count: usize) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S2;
        widgets::section_title(ui, title);
        widgets::text(ui, count.to_string(), Type::Label, p.faint);
    });
    widgets::gap(ui, space::S1);
}

/// A message for people: without web addresses, which mean nothing to
/// someone reading why something failed, and with what a person types or
/// copies in backticks, so `widgets::text` sets it in Mono, as typed: a
/// flag (`--data-dir`, whose two hyphens the reading face would
/// draw as one dash), a command (`pace-host update`), a path or a file's
/// name. What a program already put in backticks stays so.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for (i, part) in text.split('`').enumerate() {
        if i % 2 == 1 {
            // Already code.
            out.push('`');
            out.push_str(part);
            out.push('`');
        } else {
            out.push_str(&mark_code(&drop_addresses(part)));
        }
    }
    // An odd backtick left over would set the rest in Mono.
    if out.matches('`').count() % 2 == 1 {
        out = out.replace('`', "");
    }
    out
}

/// Web addresses as "the server".
fn drop_addresses(text: &str) -> String {
    let words: Vec<String> = text
        .split(' ')
        .map(|w| {
            if w.starts_with("http://") || w.starts_with("https://") {
                let end: String = w
                    .chars()
                    .rev()
                    .take_while(|c| ",.;:)".contains(*c))
                    .collect();
                format!("the server{}", end.chars().rev().collect::<String>())
            } else {
                w.to_owned()
            }
        })
        .collect();
    words.join(" ")
}

/// Puts what a person types or copies in a sentence in backticks: flags,
/// the project's commands with their words, paths and file names.
fn mark_code(text: &str) -> String {
    // The programs whose words after them are a command, as far as they
    // look like one: lowercase words and flags, not the sentence's words.
    const PROGRAMS: [&str; 7] = [
        "pace-host",
        "pace-viewer",
        "pace-remote",
        "pace",
        "tailscale",
        "systemctl",
        "loginctl",
    ];
    const SUBCOMMANDS: [&str; 14] = [
        "status", "add", "remove", "ssh", "sync", "can-open", "activity", "invite", "join",
        "update", "recover", "doctor", "settings", "up",
    ];
    const PROSE: [&str; 22] = [
        "a", "an", "the", "to", "and", "or", "on", "in", "it", "its", "there", "here", "then",
        "with", "from", "as", "if", "for", "at", "by", "again", "first",
    ];
    // A word with what surrounds it: `(`, and `).,;:` after.
    let split = |w: &str| -> (String, String, String) {
        let start = w.len() - w.trim_start_matches(['(', '"', '\'']).len();
        let core_end = w
            .trim_end_matches([')', '.', ',', ';', ':', '"', '\'', '!', '?'])
            .len();
        if core_end <= start {
            return (w.to_owned(), String::new(), String::new());
        }
        (
            w[..start].to_owned(),
            w[start..core_end].to_owned(),
            w[core_end..].to_owned(),
        )
    };
    let lone_code = |core: &str| {
        let flag = core.len() > 2
            && (core.starts_with("--")
                || (core.starts_with('-')
                    && core[1..].starts_with(|c: char| c.is_ascii_alphabetic())))
            && core
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_=.".contains(c));
        let path = (core.starts_with('/') || core.starts_with("~/")) && core.len() > 1;
        let file = core.rsplit_once('.').is_some_and(|(stem, ext)| {
            !stem.is_empty()
                && !stem.contains(' ')
                && stem
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                && [
                    "json", "toml", "log", "pem", "conf", "service", "txt", "exe", "dll", "so",
                    "plist", "app", "rpm", "deb", "AppImage", "msi",
                ]
                .contains(&ext)
        });
        flag || path || file
    };
    let words: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        let (lead, core, tail) = split(words[i]);
        let prev = i.checked_sub(1).map(|j| split(words[j]).1.to_lowercase());
        let next = words.get(i + 1).map(|w| split(w).1);
        // "pace" is also a word, so it is the program only before one of
        // its words.
        let program = PROGRAMS.contains(&core.as_str())
            && (core != "pace"
                || (tail.is_empty()
                    && next.as_deref().is_some_and(|n| SUBCOMMANDS.contains(&n))
                    && !matches!(prev.as_deref(), Some("the" | "a" | "this" | "its"))));
        if program {
            // The program, then its words while they look like a command.
            let mut parts = vec![core.clone()];
            let mut end_tail = tail.clone();
            let mut j = i + 1;
            if tail.is_empty() {
                while j < words.len() {
                    let (l, c, t) = split(words[j]);
                    let commandish = l.is_empty()
                        && !c.is_empty()
                        && !PROSE.contains(&c.as_str())
                        && c.chars().all(|ch| {
                            ch.is_ascii_lowercase()
                                || ch.is_ascii_digit()
                                || "-_=./:<>".contains(ch)
                        });
                    if !commandish {
                        break;
                    }
                    parts.push(c);
                    j += 1;
                    if !t.is_empty() {
                        end_tail = t;
                        break;
                    }
                }
            }
            out.push(format!("{lead}`{}`{end_tail}", parts.join(" ")));
            i = j.max(i + 1);
            continue;
        }
        if lone_code(&core) {
            out.push(format!("{lead}`{core}`{tail}"));
        } else {
            out.push(words[i].to_owned());
        }
        i += 1;
    }
    out.join(" ")
}

/// Where a card in the grid is on its way to (`theme::slide`), and whether
/// it just arrived.
#[derive(Clone, Copy)]
struct Placed {
    origin: egui::Pos2,
    moving: bool,
    new: bool,
}

/// Set Address and Leave the Fleet: what the phones offer on a computer
/// and on the fleet, the same way.
impl App {
    /// Where this device reaches `member`: a tailnet name or an address,
    /// kept on this device only. The roster still decides whether the
    /// computer answering there is really it.
    pub fn set_address_dialog(
        &mut self,
        ui: &mut Ui,
        member: &str,
        address: &mut String,
        error: &mut Option<String>,
    ) -> bool {
        let now = self
            .snap
            .as_ref()
            .and_then(|s| s.members.iter().find(|m| m.name == member))
            .and_then(|m| m.address.clone())
            .unwrap_or_default();
        let shown = self.shown_of(member);
        widgets::dialog_head(ui, "Set Address", Some(&shown));
        let hint = format!(
            "Where this device reaches {shown}. Your fleet's list still decides whether the \
             computer answering there is really {shown}."
        );
        let id = Id::unique(("set-address", member));
        let field = widgets::Field::new("Tailnet Name or Address")
            .id(id)
            .placeholder(&now)
            .hint(&hint)
            .error(error.as_deref())
            .mono()
            .show(ui, address);
        if !field.has_focus() && ui.memory(|m| m.focused().is_none()) {
            field.request_focus();
        }
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let mut keep = true;
        let mut save = false;
        let ready = !address.trim().is_empty();
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            save = Button::primary("Save").enabled(ready).show(ui).clicked();
        });
        if (save || enter) && ready {
            let Some(device) = self.device.clone() else {
                return false;
            };
            match device.set_fleet_host_address(member.to_owned(), address.trim().to_owned()) {
                Ok(_) => {
                    keep = false;
                    self.env.reload();
                    self.refresh_soon(&[crate::app::RefreshKind::Probe]);
                    self.notify(
                        "Address set",
                        format!("This device reaches {member} at {} now.", address.trim()),
                    );
                }
                Err(e) => *error = Some(ops::sentence(&e.to_string())),
            }
        }
        keep
    }

    /// Leave the Fleet, asked first: what leaving costs from here.
    pub fn leave_fleet_dialog(&mut self, ui: &mut Ui) -> bool {
        let Some(ask) = self.device.as_ref().map(|d| d.leave_ask()) else {
            return false;
        };
        widgets::dialog_title(ui, &ask.title);
        widgets::sentence(ui, &ask.text);
        let mut keep = true;
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            let leave = if ask.danger {
                Button::danger(&ask.button)
            } else {
                Button::primary(&ask.button)
            };
            if leave.show(ui).clicked() {
                keep = false;
                self.rejoin_now = false;
                self.rejoin_as = None;
                self.start(Action::LeaveFleet, ops::leave_fleet);
            }
        });
        keep
    }

    /// Quick Command Palette (`Ctrl+K` / `Cmd+K`): search fleet computers,
    /// open tabs, actions, and pages from the keyboard.
    pub fn palette_dialog(
        &mut self,
        ui: &mut Ui,
        query: &mut String,
        selected: &mut usize,
        focused: &mut bool,
    ) -> bool {
        enum Cmd {
            SelectTab(usize),
            CloseTab(usize),
            OpenComputer(String),
            Terminal(String),
            Files(String),
            Wake(String),
            Flow(pace_client::FlowKind),
            Page(crate::app::Page),
            LockNow,
            Theme(crate::theme::ThemeChoice),
            TextSize(crate::theme::TextSizeChoice),
            Shortcuts,
            KeptShells,
            FleetId,
            /// One of the Session Bar's acts, on the screen in front.
            Chord(crate::input::Chord),
        }
        struct Entry {
            label: String,
            hint: String,
            icon: Icon,
            cmd: Cmd,
            /// Other words a person may type for it.
            also: &'static str,
        }
        let entry = |label: String, hint: String, icon: Icon, cmd: Cmd| Entry {
            label,
            hint,
            icon,
            cmd,
            also: "",
        };

        let p = theme::palette(ui.ctx());
        // Leave room for the search field's 2px focus ring at the top of the dialog scroll area.
        ui.add_space(space::S1);
        let r = widgets::search_field(
            ui,
            Id::unique("palette-search"),
            query,
            "Jump to a computer, open tab, action, or page…",
            ui.available_width(),
        );
        if !std::mem::replace(focused, true) {
            r.request_focus();
        }
        widgets::gap(ui, space::S2);

        let rows = self.rows();
        // The computers opened last come first here: the page keeps its
        // steady order, the palette is for getting back quickly.
        let mut recent: Vec<&Row> = rows.iter().collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.opened));
        let mut entries: Vec<Entry> = Vec::new();
        let mut open_screens: Vec<String> = Vec::new();
        let titles = self.work.titles();
        for (i, tab) in self.work.tabs.iter().enumerate() {
            let (icon, kind_word, close_verb) = match tab.kind() {
                crate::workspace::Kind::Screen => {
                    open_screens.push(tab.member().to_owned());
                    let ic = rows
                        .iter()
                        .find(|r| r.member.name == tab.member())
                        .map_or(Icon::Desktop, |r| r.kind.icon());
                    (ic, "Screen Tab", "Disconnect")
                }
                crate::workspace::Kind::Shell => (Icon::Terminal, "Terminal Tab", "Close"),
                crate::workspace::Kind::Files => (Icon::Folder, "Files Tab", "Close"),
            };
            let title = &titles[i];
            entries.push(Entry {
                // A screen already open is what "open studio" means.
                also: if matches!(tab.kind(), crate::workspace::Kind::Screen) {
                    "open screen connect remote desktop"
                } else {
                    ""
                },
                ..entry(
                    format!("Show {title}"),
                    kind_word.into(),
                    icon,
                    Cmd::SelectTab(i),
                )
            });
            entries.push(entry(
                format!("{close_verb} {title}"),
                kind_word.into(),
                Icon::Leave,
                Cmd::CloseTab(i),
            ));
        }
        for row in &recent {
            if row.openable() && !row.barred && (row.status.answers() || row.status.in_session()) {
                let open = row.status.in_session();
                let status_hint = if open { "Open" } else { "Ready" };
                let has_tab = open_screens.iter().any(|n| n == &row.member.name);
                if !has_tab {
                    entries.push(Entry {
                        also: "screen connect remote desktop",
                        ..entry(
                            if open {
                                format!("Show {}", row.member.shown())
                            } else {
                                format!("Open {}", row.member.shown())
                            },
                            status_hint.into(),
                            row.kind.icon(),
                            Cmd::OpenComputer(row.member.name.clone()),
                        )
                    });
                }
                if row.ssh != Some(None) {
                    entries.push(Entry {
                        also: "shell ssh command line console",
                        ..entry(
                            format!("Terminal on {}", row.member.shown()),
                            status_hint.into(),
                            Icon::Terminal,
                            Cmd::Terminal(row.member.name.clone()),
                        )
                    });
                    entries.push(Entry {
                        also: "browse folder upload download sftp transfer",
                        ..entry(
                            format!("Files on {}", row.member.shown()),
                            status_hint.into(),
                            Icon::Folder,
                            Cmd::Files(row.member.name.clone()),
                        )
                    });
                }
            } else if row.can_wake() {
                entries.push(Entry {
                    also: "wake on lan power sleep",
                    ..entry(
                        format!("Wake {}", row.member.shown()),
                        "Offline".into(),
                        Icon::Power,
                        Cmd::Wake(row.member.name.clone()),
                    )
                });
            }
        }
        if let Some(menu) = self.fleet_menu.clone() {
            if menu.add.enabled {
                entries.push(Entry {
                    also: "add join code qr pair phone tablet computer new device enter code \
                           show code",
                    ..entry(
                        ADD_A_DEVICE.to_owned() + "…",
                        "Fleet".into(),
                        Icon::Plus,
                        Cmd::Flow(menu.add.flow.clone()),
                    )
                });
            }
            entries.push(Entry {
                also: "recovery code backup restore lost admin key",
                ..entry(
                    menu.recovery.label.clone(),
                    "Fleet".into(),
                    Icon::Key,
                    Cmd::Flow(menu.recovery.flow.clone()),
                )
            });
            entries.push(Entry {
                also: "guest invite link join someone else",
                ..entry(
                    menu.guest.label.clone(),
                    "Guest".into(),
                    Icon::ArrowRight,
                    Cmd::Flow(menu.guest.flow.clone()),
                )
            });
        }
        // Invite a Guest to each computer that can have one, as its own
        // menu offers it.
        for row in rows.iter().filter(|r| r.computer) {
            let Some(guest) = self
                .device
                .as_ref()
                .and_then(|d| d.member_menu(row.member.name.clone(), true, false))
                .and_then(|m| m.guest)
                .filter(|g| g.enabled)
            else {
                continue;
            };
            entries.push(Entry {
                also: "guest invite share link someone visitor",
                ..entry(
                    format!("Invite a Guest to {}…", row.member.shown()),
                    "Guest".into(),
                    Icon::Link,
                    Cmd::Flow(guest.flow),
                )
            });
        }
        if pace_network::keystore::is_unlocked() {
            entries.push(Entry {
                also: "lock admin unlock",
                ..entry(
                    "Lock Fleet Management Now".into(),
                    "Unlocked".into(),
                    Icon::Lock,
                    Cmd::LockNow,
                )
            });
        }
        entries.push(Entry {
            also: "tailscale network tailnet vpn headscale sign in connect internet",
            ..entry(
                "Tailscale…".into(),
                "Network".into(),
                Icon::Settings,
                Cmd::Flow(pace_client::FlowKind::Tailscale),
            )
        });
        if !rows.first().is_some_and(|r| r.barred) {
            entries.push(Entry {
                also: "kept shells running terminals tmux sessions detached",
                ..entry(
                    pace_client::running_words(None).row,
                    "Terminal".into(),
                    Icon::List,
                    Cmd::KeptShells,
                )
            });
        }
        if self.snap.as_ref().is_some_and(|s| s.fleet_id.is_some()) {
            entries.push(Entry {
                also: "fleet id identifier",
                ..entry(
                    "Show the Fleet ID".into(),
                    "Fleet".into(),
                    Icon::Fleet,
                    Cmd::FleetId,
                )
            });
        }
        // Each theme by its own words, the one in use left out: "dark"
        // finds the dark theme alone.
        for (choice, name, also) in [
            (
                crate::theme::ThemeChoice::Light,
                "Light",
                "theme appearance mode light day bright color",
            ),
            (
                crate::theme::ThemeChoice::Dark,
                "Dark",
                "theme appearance mode dark night color",
            ),
            (
                crate::theme::ThemeChoice::System,
                "System",
                "theme appearance mode system automatic follow color",
            ),
        ] {
            if self.settings.appearance.theme != choice {
                entries.push(Entry {
                    also,
                    ..entry(
                        format!("Use the {name} Theme"),
                        "Appearance".into(),
                        Icon::Settings,
                        Cmd::Theme(choice),
                    )
                });
            }
        }
        for choice in crate::theme::TextSizeChoice::ALL {
            if self.settings.appearance.text_size != choice {
                entries.push(Entry {
                    also: "text size font bigger smaller larger zoom words appearance",
                    ..entry(
                        format!("Text Size: {}", choice.name()),
                        "Appearance".into(),
                        Icon::Settings,
                        Cmd::TextSize(choice),
                    )
                });
            }
        }
        // Each computer's Recent Activity, where this device may read it.
        for row in rows.iter().filter(|r| r.computer) {
            let Some(activity) = self
                .device
                .as_ref()
                .and_then(|d| d.member_menu(row.member.name.clone(), true, false))
                .and_then(|m| m.activity)
                .filter(|a| a.enabled)
            else {
                continue;
            };
            entries.push(Entry {
                also: "recent activity log audit history who opened",
                ..entry(
                    format!("Recent Activity on {}…", row.member.shown()),
                    "Computer".into(),
                    Icon::List,
                    Cmd::Flow(activity.flow),
                )
            });
        }
        // Each device's own changes, as its menu offers them.
        for row in &rows {
            let Some(menu) = self
                .device
                .as_ref()
                .and_then(|d| d.member_menu(row.member.name.clone(), true, false))
            else {
                continue;
            };
            let shown = row.member.shown();
            for (entry_of, icon, also) in [
                (Some(menu.rename), Icon::Pencil, "rename name call"),
                (
                    menu.admin,
                    Icon::Shield,
                    "access admin key device permissions",
                ),
                (Some(menu.remove), Icon::Close, "remove delete forget"),
            ] {
                let Some(e) = entry_of.filter(|e| e.enabled) else {
                    continue;
                };
                // The device named once: Remove's label already holds it.
                let label = e.label.trim_end_matches('…');
                let label = if label.contains(shown) {
                    label.to_owned()
                } else {
                    format!("{label} ({shown})")
                };
                entries.push(Entry {
                    also,
                    ..entry(label, "Device".into(), icon, Cmd::Flow(e.flow))
                });
            }
        }
        // The screen in front: what its Session Bar does.
        if self
            .work
            .tabs
            .get(self.work.selected)
            .is_some_and(|t| t.screen().is_some())
            && self.work.open
        {
            use crate::input::Chord;
            for (label, icon, chord, also) in [
                (
                    "Mute or Unmute",
                    Icon::Sound,
                    Chord::Sound,
                    "sound audio mute volume",
                ),
                (
                    "Next Monitor",
                    Icon::Monitors,
                    Chord::NextMonitor,
                    "monitor display screen",
                ),
                (
                    "Full Screen",
                    Icon::FullScreen,
                    Chord::FullScreen,
                    "full screen window",
                ),
                (
                    "Send Ctrl+Alt+Del",
                    Icon::Keyboard,
                    Chord::CtrlAltDel,
                    "ctrl alt delete",
                ),
                (
                    "Disconnect",
                    Icon::Leave,
                    Chord::Disconnect,
                    "close leave end",
                ),
            ] {
                entries.push(Entry {
                    also,
                    ..entry(label.into(), "Screen".into(), icon, Cmd::Chord(chord))
                });
            }
        }
        entries.push(Entry {
            also: "keys keyboard hotkeys help shortcuts",
            ..entry(
                "Keyboard Shortcuts…".into(),
                "F1".into(),
                Icon::Help,
                Cmd::Shortcuts,
            )
        });
        let c = widgets::command_key();
        entries.push(entry(
            "Go to Fleet".into(),
            format!("{c}+1"),
            Icon::Fleet,
            Cmd::Page(crate::app::Page::Fleet),
        ));
        entries.push(Entry {
            also: "this computer sharing ssh share screen health",
            ..entry(
                "Go to This Computer".into(),
                format!("{c}+2"),
                Icon::Desktop,
                Cmd::Page(crate::app::Page::ThisComputer),
            )
        });
        entries.push(Entry {
            also: "settings preferences options appearance theme tray clipboard codec updates",
            ..entry(
                "Go to Settings".into(),
                format!("{c}+3"),
                Icon::Settings,
                Cmd::Page(crate::app::Page::Settings),
            )
        });

        let needle = query.trim().to_lowercase();
        let words: Vec<&str> = needle.split_whitespace().collect();
        let mut ranked: Vec<(u8, usize, Entry)> = entries
            .into_iter()
            .enumerate()
            .filter_map(|(idx, e)| {
                if needle.is_empty() {
                    return Some((0, idx, e));
                }
                // The right column is a state or a kind ("Open", "Ready"):
                // what a row does is its label and its own words, so
                // "open studio" never finds a terminal that is open.
                let label = e.label.to_lowercase();
                let everything = format!("{label} {}", e.also);
                let score = if label.starts_with(&needle) {
                    0
                } else if label.split_whitespace().any(|w| w.starts_with(&needle)) {
                    1
                } else if label.contains(&needle) {
                    2
                } else if words.iter().all(|w| {
                    everything
                        .split_whitespace()
                        .any(|word| word.starts_with(w))
                }) {
                    3
                } else {
                    return None;
                };
                Some((score, idx, e))
            })
            .collect();
        if !needle.is_empty() {
            ranked.sort_by_key(|(score, idx, _)| (*score, *idx));
        }
        let filtered: Vec<Entry> = ranked.into_iter().map(|(_, _, e)| e).collect();

        if filtered.is_empty() {
            *selected = 0;
            widgets::text(ui, "No matching commands", Type::Small, p.muted);
            return true;
        }
        if *selected >= filtered.len() {
            *selected = 0;
        }
        let mut nav_moved = false;
        if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
            *selected = (*selected + 1) % filtered.len();
            nav_moved = true;
        }
        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
            *selected = selected.checked_sub(1).unwrap_or(filtered.len() - 1);
            nav_moved = true;
        }
        let pointer_moved = ui.ctx().input(|i| i.pointer.delta() != Vec2::ZERO);
        let mut run_idx: Option<usize> =
            ui.input(|i| i.key_pressed(Key::Enter)).then_some(*selected);
        const ROW_H: f32 = 34.0;
        const ROW_GAP: f32 = 2.0;
        let list_h = (filtered.len() as f32 * (ROW_H + ROW_GAP)).clamp(ROW_H, 360.0);
        egui::ScrollArea::vertical()
            .min_scrolled_height(list_h)
            .max_height(360.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = ROW_GAP;
                for (i, entry) in filtered.iter().enumerate() {
                    let active = i == *selected;
                    let row_resp = egui::Frame::NONE
                        // The row the arrows are on, plainly: the accent's soft
                        // fill, as a chosen row has it.
                        .fill(if active {
                            p.accent_soft
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .corner_radius(egui::CornerRadius::same(theme::radius::CONTROL as u8))
                        .inner_margin(egui::Margin::symmetric(space::S2 as i8, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.set_min_height(ROW_H - 12.0);
                            ui.horizontal(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(size::ICON), Sense::hover());
                                widgets::draw_icon(ui.painter(), entry.icon, ir, p.muted);
                                widgets::text(ui, &entry.label, Type::Label, p.text);
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        widgets::text(ui, &entry.hint, Type::Small, p.muted);
                                    },
                                );
                            });
                        })
                        .response
                        .interact(Sense::click());
                    if active && nav_moved {
                        row_resp.scroll_to_me(None);
                    }
                    if pointer_moved && row_resp.hovered() {
                        *selected = i;
                    }
                    if row_resp.clicked() {
                        run_idx = Some(i);
                    }
                }
            });
        if let Some(idx) = run_idx {
            let entry = &filtered[idx];
            match &entry.cmd {
                Cmd::SelectTab(i) => self.work.show(*i),
                Cmd::CloseTab(i) => self.close_tab(*i, false),
                Cmd::OpenComputer(name) => {
                    if let Some(row) = rows.iter().find(|r| &r.member.name == name) {
                        self.open(&row.member);
                    }
                }
                Cmd::Terminal(name) => {
                    if let Some(row) = rows.iter().find(|r| &r.member.name == name) {
                        self.act(ui, row, Some(MenuAction::Terminal));
                    }
                }
                Cmd::Files(name) => {
                    if let Some(row) = rows.iter().find(|r| &r.member.name == name) {
                        self.act(ui, row, Some(MenuAction::Files));
                    }
                }
                Cmd::Wake(name) => {
                    self.start_quiet(pace_client::FlowKind::Wake {
                        computer: name.clone(),
                    });
                }
                Cmd::Flow(kind) => self.start_flow(kind.clone()),
                Cmd::Chord(chord) => {
                    let index = self.work.selected;
                    self.chord(index, *chord);
                }
                Cmd::Page(page) => self.go(*page),
                Cmd::LockNow => pace_network::keystore::lock_now(),
                Cmd::Theme(choice) => {
                    let (ctx, choice) = (ui.ctx().clone(), *choice);
                    self.set_appearance(&ctx, |a| a.theme = choice);
                }
                Cmd::TextSize(choice) => {
                    let (ctx, choice) = (ui.ctx().clone(), *choice);
                    self.set_appearance(&ctx, |a| a.text_size = choice);
                }
                // The sheet takes the palette's place.
                Cmd::Shortcuts => self.dialog = Some(Dialog::Shortcuts),
                Cmd::KeptShells => self.open_kept_shells(),
                Cmd::FleetId => {
                    if let Some(id) = self.snap.as_ref().and_then(|s| s.fleet_id.clone()) {
                        widgets::show_large(
                            ui.ctx(),
                            widgets::Large::from(&pace_client::kit::fleet_id_large(id.clone())),
                        );
                    }
                }
            }
            return false;
        }
        true
    }

    /// Before closing the window ends what is open: Quit Pace Remote?, or
    /// Hide Pace Remote? where it goes to the tray. Keep Open is the
    /// default, so Enter or a slip keeps everything.
    fn confirm_close_dialog(&mut self, ui: &mut Ui, quit: bool) -> bool {
        let (computers, transfers) = self.closing_ends(quit);
        widgets::dialog_title(
            ui,
            if quit {
                "Quit Pace Remote?"
            } else {
                "Hide Pace Remote?"
            },
        );
        // "studio", "studio and server", "studio, server and den".
        let names = match computers.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        let stops = match transfers {
            0 => String::new(),
            1 => "1 file transfer".to_owned(),
            n => format!("{n} file transfers"),
        };
        let detail = match (computers.is_empty(), stops.is_empty()) {
            (false, true) => format!("This disconnects {names}."),
            (false, false) => format!("This disconnects {names} and stops {stops}."),
            (true, _) => format!("This stops {stops}."),
        };
        widgets::sentence(ui, detail);
        let mut keep = true;
        widgets::dialog_buttons_in_order(ui, |ui| {
            let stay = Button::secondary("Keep Open").show(ui);
            if ui.memory(|m| m.focused().is_none()) {
                stay.request_focus();
            }
            if stay.clicked() {
                keep = false;
            }
            let go = if quit { "Quit" } else { "Hide and Disconnect" };
            if Button::danger(go).show(ui).clicked() {
                let ctx = ui.ctx().clone();
                if quit {
                    self.quit();
                } else {
                    self.hide(&ctx);
                }
                keep = false;
            }
        });
        keep
    }
}
