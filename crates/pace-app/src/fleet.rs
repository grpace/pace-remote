//! What this app knows of each device of the fleet, its menu and what the
//! menu does, the dialogs, and the Command Palette. The pages that show
//! the devices are `crate::home`, `crate::fleet_table` and
//! `crate::sidebar`.

use crate::{
    app::{App, Dialog},
    ops::{self, Action, Open},
    tailnet::Device,
    theme::{self, Type, size, space},
    widgets::{self, Button, Icon, Lamp, MenuRow},
};
use eframe::egui::{self, Id, Key, Sense, Ui, Vec2};
use pace_network::fleet::Member;
use pace_network::lock::Locked;
use std::time::Duration;

/// Adding a device to the fleet, by the one name every app gives it.
pub use pace_client::ADD_A_DEVICE;
use pace_client::{
    DeviceKind, DeviceNow, FleetDevice, HOST_ONLY_HERE, HostCheck, Reach, SessionNow, Shown,
    TailnetSays,
};

/// How a device stands: the shared core's (`pace_client::status`), which
/// every app shows.
pub use pace_client::DeviceStatus as Status;

/// A device of the fleet as this app shows it: its entry in the fleet's
/// list, and what the shared core says of it.
#[derive(Clone)]
pub struct Row {
    pub member: Member,
    pub device: FleetDevice,
    pub now: DeviceNow,
    pub status: Status,
    /// This computer is host only: nothing of another opens here.
    pub barred: bool,
    /// SSH as the host said at the last check: `None` when it has not
    /// said, `Some(None)` when SSH is off, else its port.
    pub ssh: Option<Option<u16>>,
}

impl Row {
    /// What the core says of it.
    pub fn core(&self) -> Shown<'_> {
        Shown {
            device: &self.device,
            now: &self.now,
            status: self.status,
            barred: self.barred,
            tries: false,
        }
    }

    /// Another computer of the fleet.
    pub fn openable(&self) -> bool {
        self.core().openable()
    }

    /// It answers, and may be opened from here.
    pub fn opens(&self) -> bool {
        self.core().opens()
    }

    /// Its one status, with when its Tailscale key expires where there is
    /// room for it (`long`).
    pub fn shown(&self, long: bool) -> (Lamp, String) {
        let (kind, word) = self.core().word(long);
        (widgets::lamp_of(kind, self.status.working()), word)
    }

    /// Whether Wake is what it needs now.
    pub fn can_wake(&self) -> bool {
        self.core().can_wake()
    }

    /// A computer that doesn't answer now, as far as this device can tell.
    pub fn out_of_reach(&self) -> bool {
        self.openable() && self.status.out_of_reach()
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

/// `7 ms` from a round trip.
pub fn ms(rtt: Duration) -> String {
    format!("{} ms", rtt.as_millis().max(1))
}

impl App {
    /// The delay to a computer: its picture's while that is seen here, in
    /// a tab in front or a window of its own, else the last check's round
    /// trip. A screen behind something is sent nothing to measure by.
    fn delay_to(&self, member: &Member) -> Option<u32> {
        let picture = match self.work.screen_of(&member.name) {
            Some(at) if self.work.seen(at) => self.work.tabs[at].screen()?.meter().map(|m| m.1),
            Some(_) => None,
            None => self
                .sessions
                .get(&member.name)
                .and_then(|s| s.meter)
                .map(|m| m.1),
        };
        let checked = || Some(self.probes.get(&member.host?)?.as_ref().ok()?.rtt);
        Some(picture.or_else(checked)?.as_millis() as u32)
    }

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
        let shown = |name: String| {
            snap.members
                .iter()
                .find(|o| o.name.eq_ignore_ascii_case(&name))
                .map_or(name, |o| o.shown().to_owned())
        };
        let front = self.work.in_front().map(|t| t.member().to_owned());
        let (known, nows): (Vec<FleetDevice>, Vec<DeviceNow>) = snap
            .members
            .iter()
            .zip(found)
            .map(|(m, device)| {
                let probe = m.host.and_then(|h| self.probes.get(&h));
                let os = device.and_then(|d| d.os.clone()).unwrap_or_default();
                let computer = m.host.is_some();
                let fleet_device = FleetDevice {
                    name: m.name.clone(),
                    label: m.shown().to_owned(),
                    computer,
                    this_device: me.as_deref() == Some(m.name.as_str()),
                    role: pace_client::FleetRole::of(m),
                    kind: DeviceKind::of(
                        snap.chassis.get(&m.name).map_or("", |c| c.word()),
                        &os,
                        &format!("{} {}", m.shown(), m.name),
                        computer,
                    ),
                    os,
                    groups: snap
                        .groups
                        .iter()
                        .filter(|g| m.host.is_some_and(|k| g.computers.contains(&k)))
                        .map(|g| g.name.clone())
                        .collect(),
                    wakeable: snap.wakeable.contains(&m.name),
                    seen: self.last_seen.get(&m.name).cloned(),
                    opened: self.settings.opened.get(&m.name).copied(),
                    picture: self.pictures.kept.get(&m.name).cloned(),
                };
                let tailnet = match device.map(|d| d.online) {
                    Some(true) => TailnetSays::Online,
                    Some(false) => TailnetSays::Offline,
                    None if self.tailnet.is_some() && m.tailnet.is_some() => TailnetSays::Unlisted,
                    None => TailnetSays::Unmatched,
                };
                let session = self.session_state(&m.name).filter(|s| !s.over());
                let now = DeviceNow {
                    // The session's own word; an ended one is the
                    // computer's again.
                    session: session.map(|state| match state {
                        ops::SessionState::Live => SessionNow::Live,
                        ops::SessionState::Connecting | ops::SessionState::AskingOwner(_) => {
                            SessionNow::Connecting
                        }
                        ops::SessionState::NoPicture => SessionNow::NoPicture,
                        _ => SessionNow::Reconnecting,
                    }),
                    check: probe.map(|p| check(p, me.as_deref(), &shown)),
                    why: match probe {
                        Some(Err(why)) => plain(why),
                        _ => String::new(),
                    },
                    checking: probe.is_none(),
                    waking: self.waking.contains(&m.name),
                    tailnet: Some(tailnet),
                    key_days: device
                        .and_then(|d| d.key_expires)
                        // Whole days left, rounded up: nine days less a
                        // minute is still "9 days".
                        .map(|t| (t as i64 - now + 86_399).div_euclid(86_400)),
                    open: self.work.tabs.iter().any(|t| t.member() == m.name)
                        || self.sessions.contains_key(&m.name),
                    front: front.as_deref() == Some(m.name.as_str()),
                    delay_ms: self.delay_to(m),
                    viewing_here: !computer && here.iter().any(|n| n.eq_ignore_ascii_case(&m.name)),
                    terminal_first: self.settings.terminal_first.contains(&m.name),
                    ..DeviceNow::of(&m.name)
                };
                (fleet_device, now)
            })
            .unzip();
        let statuses = pace_client::status::statuses(&known, &nows);
        let mut rows: Vec<Row> = snap
            .members
            .iter()
            .zip(known.into_iter().zip(nows))
            .zip(statuses)
            .map(|((member, (device, now)), status)| Row {
                member: member.clone(),
                ssh: now
                    .check
                    .as_ref()
                    .filter(|c| c.services_known)
                    .map(|c| c.ssh_port),
                device,
                now,
                status,
                barred: snap.host_only,
            })
            .collect();
        // A steady order, so a card is where it was a moment ago: this
        // device first, then by name. What was opened last is the
        // Command Palette's order, not the page's.
        rows.sort_by(|a, b| {
            b.device
                .this_device
                .cmp(&a.device.this_device)
                .then_with(|| {
                    a.member
                        .name
                        .to_lowercase()
                        .cmp(&b.member.name.to_lowercase())
                })
        });
        rows
    }

    /// The fleet's own menu, beside Add: what the fleet's key and its
    /// recovery code do from here.
    pub(crate) fn fleet_menu(&mut self, ui: &mut Ui) {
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
        // or end: also under the strip's plus, once a tab is open.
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

    /// What Home and Fleet say for as long as it is true: that this device is no longer an admin device, or that nothing gets the fleet
    /// back if it is lost. One that can be put away stays away.
    pub(crate) fn fleet_banners(&mut self, ui: &mut Ui) {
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

    /// Whether a click opens a terminal on this machine rather than its
    /// screen: the person chose so for it, and SSH is not off there.
    fn terminal_first(&self, row: &Row) -> bool {
        row.core().terminal_first()
    }

    /// Does what was chosen in a device's menu.
    pub(crate) fn act(&mut self, ui: &Ui, row: &Row, action: Option<MenuAction>) {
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

    /// A device's menu, the same from its card, its rows and the sidebar.
    pub(crate) fn menu(&mut self, ui: &mut Ui, row: &Row) -> Option<MenuAction> {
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
                row.core().why_not()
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
                Status::Ready | Status::OpenElsewhere | Status::NotSharing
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
                row.core().why_not()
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
            shell = Some((off || gone, why, !off && row.device.computer));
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
                if row.device.computer
                    && !row.device.this_device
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
            let chosen = if row.device.computer {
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
            let (title, text) = pace_client::status::host_only_here();
            self.fail(ops::Problem::new(title, text));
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

/// A choice in a device's menu.
#[derive(Clone)]
pub(crate) enum MenuAction {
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
    /// One of the fleet's flows: Wake, Make Admin, Recent Activity, a
    /// group, Remove.
    Flow(pace_client::FlowKind),
}

/// What a probe heard, as the core's check: who has the computer open (every
/// device but this one, `me`, as people named them, by `shown`), its
/// guests, what it serves and how it was reached.
fn check(
    probe: &Result<ops::Probe, String>,
    me: Option<&str>,
    shown: &impl Fn(String) -> String,
) -> HostCheck {
    let Ok(probe) = probe else {
        return HostCheck {
            address: String::new(),
            reach: Reach::Offline,
            services_known: false,
            ssh_port: None,
            way: String::new(),
        };
    };
    let most = pace_protocol::control::MAX_VIEWERS;
    let services = probe.services.as_ref();
    HostCheck {
        address: String::new(),
        reach: Reach::Ready {
            open_on: services
                .iter()
                .flat_map(|s| &s.viewers)
                .take(most)
                // A peer's words: plain text, cut short.
                .map(|n| pace_protocol::text::shown_within(n, 64).into_owned())
                .filter(|n| !n.is_empty() && Some(n.as_str()) != me)
                .map(shown)
                .collect(),
            // Strangers' words, as plain text.
            guests: services
                .iter()
                .flat_map(|s| &s.guests)
                .take(most)
                .map(|n| pace_protocol::guest::shown_name(n))
                .collect(),
        },
        services_known: services.is_some(),
        ssh_port: services.and_then(|s| s.ssh),
        way: if probe.way == pace_network::reach::Way::Given {
            String::new()
        } else {
            probe.way.label().to_owned()
        },
    }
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
            theme::density(ui.ctx()).control,
        );
        if !std::mem::replace(focused, true) {
            r.request_focus();
        }
        widgets::gap(ui, space::S2);

        let rows = self.rows();
        // The computers opened last come first here: the page keeps its
        // steady order, the palette is for getting back quickly.
        let mut recent: Vec<&Row> = rows.iter().collect();
        recent.sort_by_key(|r| std::cmp::Reverse(r.device.opened));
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
                        .map_or(Icon::Desktop, |r| widgets::kind_icon(r.device.kind));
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
                            widgets::kind_icon(row.device.kind),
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
        for row in rows.iter().filter(|r| r.device.computer) {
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
        for row in rows.iter().filter(|r| r.device.computer) {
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
        entries.push(Entry {
            also: "home computers start",
            ..entry(
                "Go to Home".into(),
                format!("{c}+1"),
                Icon::Home,
                Cmd::Page(crate::app::Page::Home),
            )
        });
        entries.push(Entry {
            also: "fleet devices table groups",
            ..entry(
                "Go to Fleet".into(),
                format!("{c}+2"),
                Icon::Fleet,
                Cmd::Page(crate::app::Page::Fleet),
            )
        });
        entries.push(Entry {
            also: "this computer sharing ssh share screen health",
            ..entry(
                "Go to This Computer".into(),
                format!("{c}+3"),
                Icon::Desktop,
                Cmd::Page(crate::app::Page::ThisComputer),
            )
        });
        entries.push(Entry {
            also: "settings preferences options appearance theme tray clipboard codec updates",
            ..entry(
                "Go to Settings".into(),
                format!("{c}+4"),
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
        // Its rows are a menu's: an icon, what it does, and at the right a
        // state or its keys.
        let row_h = theme::density(ui.ctx()).row;
        const ROW_GAP: f32 = space::S0_5;
        const SHOWN: f32 = 400.0;
        let list_h = (filtered.len() as f32 * (row_h + ROW_GAP) - ROW_GAP).min(SHOWN);
        egui::ScrollArea::vertical()
            .min_scrolled_height(list_h)
            .max_height(SHOWN)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = ROW_GAP;
                for (i, entry) in filtered.iter().enumerate() {
                    let (rect, row) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), row_h),
                        Sense::click(),
                    );
                    row.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::MenuItem,
                            true,
                            i == *selected,
                            &entry.label,
                        )
                    });
                    if i == *selected && nav_moved {
                        row.scroll_to_me(None);
                    }
                    if pointer_moved && row.hovered() {
                        *selected = i;
                    }
                    if row.clicked() {
                        run_idx = Some(i);
                    }
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    // The row the arrows are on, plainly: the accent's soft
                    // fill, as a chosen row has it.
                    if i == *selected {
                        ui.painter().rect_filled(
                            rect,
                            egui::CornerRadius::same(theme::radius::CONTROL as u8),
                            p.accent_soft,
                        );
                    }
                    let icon = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + space::S3 + size::ICON / 2.0, rect.center().y),
                        Vec2::splat(size::ICON),
                    );
                    widgets::draw_icon(ui.painter(), entry.icon, icon, p.muted);
                    let hint = widgets::galley(ui, &entry.hint, Type::Small, p.muted);
                    let hint_x = rect.right() - space::S3 - hint.size().x;
                    let x = icon.right() + space::S3;
                    let words = widgets::elided(
                        ui,
                        &entry.label,
                        Type::Label,
                        p.text,
                        hint_x - space::S3 - x,
                    );
                    for (x, g) in [(x, words), (hint_x, hint)] {
                        let at = egui::pos2(x, rect.center().y - g.size().y / 2.0);
                        ui.painter().galley(at, g, p.text);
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
