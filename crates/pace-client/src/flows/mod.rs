//! The flows, one module each, and how an app gets into them: which a
//! member's menu offers, what the Fleet page says needs doing.
//!
//! Every word a person reads while walking a flow is in this folder (the
//! computers' own answers, and what `pace-cli` says of a failure, pass
//! through as they are). An app draws; it words nothing here.

mod activity;
mod add;
pub mod gallery;
mod groups;
mod guests;
mod members;
mod permissions;
mod recovery;
mod rekey;
mod setup;
pub(crate) mod share;
mod tailnet;
mod wake;
pub(crate) mod words;

use crate::{
    Device,
    flow::{Flow, FlowKind, Tone},
};
use std::sync::Arc;
use words::This;

/// A way into a flow: a menu row or a button, with what it starts.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FlowEntry {
    /// What to give `Device::start_flow`.
    pub flow: FlowKind,
    /// What the row or button says.
    pub label: String,
    /// Whether it can be chosen now.
    pub enabled: bool,
    /// Why it is disabled, for a tooltip or a line under it; else empty.
    pub why: String,
    /// It removes something: drawn in the danger color.
    pub danger: bool,
    /// For a row that is on or off (a computer in a group): which.
    pub checked: Option<bool>,
}

impl FlowEntry {
    fn new(flow: FlowKind, label: impl Into<String>) -> Self {
        Self {
            flow,
            label: label.into(),
            enabled: true,
            why: String::new(),
            danger: false,
            checked: None,
        }
    }
    fn unless(mut self, disabled: bool, why: impl Into<String>) -> Self {
        if disabled {
            self.enabled = false;
            self.why = why.into();
        }
        self
    }
    fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// What a member's menu offers of the fleet's flows. The app puts each
/// where its own menu has room for it, among what it offers itself (Open,
/// Terminal, Files).
#[derive(Debug, Clone, uniffi::Record)]
pub struct MemberMenu {
    /// Wake, for a computer.
    pub wake: Option<FlowEntry>,
    /// Device Access: its role, for a device a
    /// person carries.
    pub admin: Option<FlowEntry>,
    /// Recent Activity, for a computer.
    pub activity: Option<FlowEntry>,
    /// Invite a Guest, for a computer: the invite, and who is its guest.
    pub guest: Option<FlowEntry>,
    /// The heading over a computer's groups, the fleet's groups each with
    /// whether the computer is in it, and New Group. Empty for a device.
    pub groups_title: String,
    /// The fleet's groups, each with whether the computer is in it.
    pub groups: Vec<FlowEntry>,
    /// New Group, for a computer.
    pub new_group: Option<FlowEntry>,
    /// Rename, for any member.
    pub rename: FlowEntry,
    /// Remove, for any member.
    pub remove: FlowEntry,
}

/// What the Fleet page's own buttons start.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FleetMenu {
    /// Add.
    pub add: FlowEntry,
    /// Make a Recovery Code while the fleet has none, else Use Recovery
    /// Code.
    pub recovery: FlowEntry,
    /// Join as a Guest: an invite to someone else's computer.
    pub guest: FlowEntry,
}

/// What a group's heading offers.
#[derive(Debug, Clone, uniffi::Record)]
pub struct GroupMenu {
    /// Connect All's label, and why it is disabled when no computer of
    /// the group can be opened. The app starts `FlowKind::ConnectAll`
    /// with the computers that answer now.
    pub connect_all: String,
    /// Why Connect All is disabled, when no computer of the group can be
    /// opened.
    pub connect_all_none: String,
    /// Rename the group.
    pub rename: FlowEntry,
    /// Delete the group.
    pub delete: FlowEntry,
    /// The filter's choice that shows every computer.
    pub all_computers: String,
}

/// Something the Fleet page says for as long as it is true.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FleetNotice {
    /// What kind of news it is.
    pub tone: Tone,
    /// Its title.
    pub title: String,
    /// What it says.
    pub text: String,
    /// What can be done about it, when something can.
    pub action: Option<FlowEntry>,
    /// A name to remember it by once the person puts it away; `None` for
    /// one that stays.
    pub dismiss_as: Option<String>,
}

#[uniffi::export]
impl Device {
    /// Begins a flow. Draw [`Flow::screen`], and hear of changes through
    /// [`Flow::watch`]; a flow with nothing to draw (waking a computer)
    /// says everything through its effects and then finishes.
    pub fn start_flow(self: Arc<Self>, kind: FlowKind) -> Arc<Flow> {
        match kind {
            FlowKind::Setup { name } => setup::start(self, name),
            FlowKind::Add => add::start(self),
            FlowKind::Remove { name } => members::remove(self, name),
            FlowKind::Permissions { name } => members::permissions(self, name),
            FlowKind::RenameMember { name } => members::rename(self, name),
            FlowKind::MakeAdmin { name } => members::make_admin(self, name),
            FlowKind::MakeRecoveryCode { fresh } => recovery::make_code(self, fresh),
            FlowKind::UseRecoveryCode => recovery::use_code(self),
            FlowKind::NewGroup { computer } => groups::name(self, groups::Naming::New { computer }),
            FlowKind::RenameGroup { group } => groups::name(self, groups::Naming::Rename { group }),
            FlowKind::DeleteGroup { group } => groups::delete(self, group),
            FlowKind::SetInGroup {
                group,
                computer,
                inside,
            } => groups::set(self, group, computer, inside),
            FlowKind::ConnectAll {
                group,
                ready,
                not_ready,
            } => groups::connect_all(self, group, ready, not_ready),
            FlowKind::SignInNewKey { computer } => rekey::start(self, computer),
            FlowKind::Activity { computer } => activity::start(self, computer),
            FlowKind::Wake { computer } => wake::start(self, computer),
            FlowKind::ThisComputer => share::start(self),
            FlowKind::Tailscale => tailnet::start(self),
            FlowKind::InviteGuest { computer } => guests::invite(self, computer),
            FlowKind::JoinAsGuest { link } => guests::join(self, link),
            FlowKind::JoinInvite { name, code } => setup::start_with_invite(self, name, code),
            FlowKind::SystemPermissions { first_run } => permissions::start(self, first_run),
            FlowKind::Gallery => gallery::start(self),
        }
    }

    /// Every member's menu at once, by name, for a list that draws them
    /// all: `awake` and `waking` name the computers that answer now and
    /// those being woken.
    pub fn member_menus(
        &self,
        awake: Vec<String>,
        waking: Vec<String>,
    ) -> std::collections::HashMap<String, MemberMenu> {
        let Ok(Some(fleet)) = self.fleet_dir().load() else {
            return Default::default();
        };
        fleet
            .roster
            .members
            .iter()
            .filter_map(|m| {
                let menu = self.menu_of(
                    &fleet,
                    &m.name,
                    awake.contains(&m.name),
                    waking.contains(&m.name),
                )?;
                Some((m.name.clone(), menu))
            })
            .collect()
    }
}

impl Device {
    /// What `name`'s menu offers. `awake`: the app's last check found it
    /// answering; `waking`: a Wake for it is running.
    pub fn member_menu(&self, name: String, awake: bool, waking: bool) -> Option<MemberMenu> {
        let fleet = self.fleet_dir().load().ok().flatten()?;
        self.menu_of(&fleet, &name, awake, waking)
    }

    fn menu_of(
        &self,
        fleet: &pace_network::fleet::Fleet,
        name: &str,
        awake: bool,
        waking: bool,
    ) -> Option<MemberMenu> {
        let member = fleet.roster.member(name)?.clone();
        let name = member.name.clone();
        // What the person reads; `name` is what the flows are given.
        let shown = member.shown().to_owned();
        let own = self.own_keys();
        let me = member.keys().iter().any(|k| own.contains(k));
        let admin = self.paths().holds_root_key();
        let computer = member.host.is_some();
        let host_only = self.paths().host_only();

        let wake = (computer && !me).then(|| {
            let known = pace_cli::wake::wakeable(&self.paths()).contains(&name);
            let no_sender = member
                .host
                .and_then(|key| pace_cli::wake::no_sender_words(&self.paths().fleet, &key, &shown));
            let why = if awake {
                format!("{shown} is awake.")
            } else if waking {
                format!("Already waking {shown}.")
            } else if let Some(no_sender) = no_sender {
                no_sender
            } else {
                format!(
                    "Pace Remote doesn't know how to wake {shown} yet. It learns once {shown} runs \
                     this version while awake, with Wake-on-LAN on."
                )
            };
            FlowEntry::new(
                FlowKind::Wake {
                    computer: name.clone(),
                },
                "Wake",
            )
            .unless(awake || waking || !known, why)
            .unless(host_only, words::HOST_ONLY_HERE)
        });

        // Unified Device Access sheet for every fleet member (Admin Device
        // standing, Capabilities, and collapsible Technical Details).
        let admin_entry = Some(FlowEntry::new(
            FlowKind::Permissions { name: name.clone() },
            "Device Access…",
        ));

        // What devices did on it, from its own log: this computer's here,
        // another's on an admin device, which alone may read it.
        let activity = computer.then(|| {
            FlowEntry::new(
                FlowKind::Activity {
                    computer: name.clone(),
                },
                "Recent Activity…",
            )
            .unless(
                !admin && !me,
                "Only an admin device (holding the fleet key) reads another computer's log.",
            )
        });

        let (mut groups, mut new_group) = (Vec::new(), None);
        if computer {
            for group in &fleet.roster.groups {
                let inside = member.host.is_some_and(|k| group.computers.contains(&k));
                let mut entry = FlowEntry::new(
                    FlowKind::SetInGroup {
                        group: group.name.clone(),
                        computer: name.clone(),
                        inside: !inside,
                    },
                    &group.name,
                )
                .unless(!admin, words::NOT_ADMIN_GROUPS);
                entry.checked = Some(inside);
                groups.push(entry);
            }
            new_group = Some(
                FlowEntry::new(
                    FlowKind::NewGroup {
                        computer: name.clone(),
                    },
                    "New Group…",
                )
                .unless(!admin, words::NOT_ADMIN_GROUPS),
            );
        }

        let rename = FlowEntry::new(FlowKind::RenameMember { name: name.clone() }, "Rename…")
            .unless(!admin, "Only an admin device can rename devices.");

        let remove = FlowEntry::new(
            FlowKind::Remove { name: name.clone() },
            format!("Remove {shown}…"),
        )
        .danger()
        .unless(
            !admin || me,
            if me {
                "You're using it. Remove it from another device."
            } else {
                "Only an admin device can remove devices."
            },
        );

        Some(MemberMenu {
            wake,
            admin: admin_entry,
            activity,
            // Any device of the fleet that opens computers may invite a
            // guest to one: it already has the whole computer.
            // A host-only computer, only to itself.
            guest: computer
                .then(|| guests::entry(&name).unless(host_only && !me, words::HOST_ONLY_HERE)),
            groups_title: if computer {
                "Groups".to_owned()
            } else {
                String::new()
            },
            groups,
            new_group,
            rename,
            remove,
        })
    }
}

#[uniffi::export]
impl Device {
    /// What the Fleet page's own buttons start.
    pub fn fleet_menu(&self) -> FleetMenu {
        let paths = self.paths();
        let admin = paths.holds_root_key();
        let has_code = self
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .is_some_and(|f| f.roster.recovery().is_some());
        FleetMenu {
            add: FlowEntry::new(FlowKind::Add, words::ADD_A_DEVICE).unless(
                !admin,
                "Only an admin device (holding the fleet key) can add devices.",
            ),
            recovery: if admin && !has_code {
                FlowEntry::new(
                    FlowKind::MakeRecoveryCode { fresh: false },
                    "Make a Recovery Code…",
                )
            } else {
                FlowEntry::new(FlowKind::UseRecoveryCode, "Use Recovery Code…")
            },
            guest: guests::join_entry(),
        }
    }

    /// What `group`'s heading offers.
    pub fn group_menu(&self, group: String) -> GroupMenu {
        let admin = self.paths().holds_root_key();
        GroupMenu {
            connect_all: crate::home::OPEN_ALL.into(),
            connect_all_none: if self.paths().host_only() {
                words::HOST_ONLY_HERE.into()
            } else {
                "This group has no computer to open.".into()
            },
            rename: FlowEntry::new(
                FlowKind::RenameGroup {
                    group: group.clone(),
                },
                "Rename…",
            )
            .unless(!admin, words::NOT_ADMIN_GROUPS),
            delete: FlowEntry::new(
                FlowKind::DeleteGroup {
                    group: group.clone(),
                },
                format!("Delete {group}…"),
            )
            .danger()
            .unless(!admin, words::NOT_ADMIN_GROUPS),
            all_computers: "All Computers".into(),
        }
    }

    /// What the Fleet page says for as long as it is true: that a computer
    /// has a new key to sign in, that this device is no longer an admin
    /// device, that its key is gone, that nothing gets the fleet back if it
    /// is lost. Asks the person nothing.
    pub fn fleet_notices(&self) -> Vec<FleetNotice> {
        let Some(managed) = self.managed_fleet() else {
            return Vec::new();
        };
        if self.removal().is_some() {
            return Vec::new();
        }
        let mut notices = if managed.manages {
            rekey::notices(self)
        } else {
            Vec::new()
        };
        if self.paths().host_only() {
            notices.push(FleetNotice {
                tone: Tone::Good,
                title: "This computer is host only".into(),
                text:
                    "Your other devices can open it, and it can't open them. An admin device can \
                       change that in this computer's Device Access."
                        .into(),
                action: None,
                dismiss_as: Some("host-only".into()),
            });
        }
        notices.extend(self.standing_notices(&managed));
        notices.extend(self.permissions_notice());
        notices
    }

    /// Leave the Fleet, asked before the person confirms it: what leaving
    /// costs from here, above all, on the only admin device, whether
    /// anything gets the fleet key back. A fleet of this device alone
    /// loses nothing by it (a fleet started by mistake on a second
    /// computer), so that one is said plainly, and isn't drawn as danger.
    pub fn leave_ask(&self) -> LeaveAsk {
        let this = This::of(self).upper();
        let sets = if share::shared_here(self) {
            format!("{this} stops sharing, and sets")
        } else {
            format!("{this} sets")
        };
        let own = self.own_keys();
        let alone = self.fleet_dir().load().ok().flatten().is_some_and(|f| {
            f.roster
                .members
                .iter()
                .all(|m| m.keys().iter().any(|k| own.contains(k)))
        });
        let ask = |text: String, danger: bool| LeaveAsk {
            title: "Leave the Fleet?".into(),
            text,
            button: "Leave the Fleet".into(),
            danger,
        };
        if alone {
            return ask(
                format!(
                    "{this} is the only one in this fleet, so nothing else is lost. It goes back \
                     to setup, where you can join your fleet or start one."
                ),
                false,
            );
        }
        match self.managed_fleet().filter(|m| m.manages) {
            None => ask(
                format!(
                    "{sets} the fleet's files and its keys aside, without deleting them. Your \
                     other devices keep letting it in until an admin device removes it."
                ),
                true,
            ),
            Some(m) if m.way_back.managers <= 1 && !m.way_back.code => ask(
                format!(
                    "{this} is your only admin device, and your fleet has no recovery code. Make \
                     one, or make another device an admin device, before leaving, or you'll need \
                     to add every device again."
                ),
                true,
            ),
            Some(m) if m.way_back.managers <= 1 => ask(
                format!(
                    "{this} is your only admin device. Its copy of the fleet key goes aside with \
                     it, and only your recovery code gets admin access back."
                ),
                true,
            ),
            Some(_) => ask(
                format!(
                    "{sets} the fleet's files, its keys and its copy of the fleet key aside. \
                     Remove it from another admin device too."
                ),
                true,
            ),
        }
    }
}

/// Leave the Fleet's question, as every app asks it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct LeaveAsk {
    /// The dialog's title.
    pub title: String,
    /// What leaving costs from here.
    pub text: String,
    /// The button that leaves.
    pub button: String,
    /// Whether that button is drawn as danger: leaving loses something.
    pub danger: bool,
}

impl Device {
    /// What the Fleet page says while a permission Pace Remote needs is
    /// off: which, and the way to the Permissions page.
    fn permissions_notice(&self) -> Option<FleetNotice> {
        let measured = self.measured_permissions();
        let mut names: Vec<&str> = measured
            .iter()
            .filter(|m| crate::permissions::needed(m))
            .map(|m| crate::permissions::name(m.grant))
            .collect();
        names.dedup();
        let (list, is) = match names.as_slice() {
            [] => return None,
            [one] => ((*one).to_owned(), "is"),
            [rest @ .., last] => (format!("{} and {last}", rest.join(", ")), "are"),
        };
        Some(FleetNotice {
            tone: Tone::Warning,
            title: "Pace Remote needs a permission".into(),
            text: format!("{list} {is} off here, so part of Pace Remote can't work."),
            action: Some(FlowEntry::new(
                FlowKind::SystemPermissions { first_run: false },
                "Open Permissions",
            )),
            dismiss_as: None,
        })
    }

    /// What the Fleet page says of this device's own standing.
    fn standing_notices(&self, managed: &crate::manage::ManagedFleet) -> Vec<FleetNotice> {
        let this = This::of(self);
        // A banner put away is put away for this fleet: a new fleet on the
        // same device is asked again.
        let fleet = self
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .map(|f| f.id())
            .unwrap_or_default();
        let dismiss = |kind: &str| Some(format!("{kind} {fleet}"));
        let use_code = FlowEntry::new(FlowKind::UseRecoveryCode, "Use Recovery Code…");
        // A banner's fix names what it does; no question follows it, so no
        // ellipsis (one reads as cut off at a banner's size).
        let make_code = FlowEntry::new(
            FlowKind::MakeRecoveryCode { fresh: false },
            "Make a Recovery Code",
        );
        if managed.replaced_key {
            return vec![FleetNotice {
                tone: Tone::Warning,
                title: format!("{} is no longer an admin device", this.upper()),
                text: format!(
                    "Another device replaced the fleet key with the recovery code, so {}'s copy \
                     no longer works. That device can make this one an admin device again. If \
                     none of yours did this, take the fleet back with the recovery code.",
                    this.lower()
                ),
                action: Some(use_code),
                dismiss_as: None,
            }];
        }
        if managed.lost_key {
            return vec![FleetNotice {
                tone: Tone::Danger,
                title: format!("{}'s fleet key is gone", this.upper()),
                text: format!(
                    "Your fleet's list says {this} is an admin device, but the fleet key is gone \
                     from it (wiped, restored from a backup, or replaced). On another admin \
                     device, open Device Access for {this}. If none is left, use the recovery code.",
                    this = this.lower()
                ),
                action: Some(use_code),
                dismiss_as: None,
            }];
        }
        if !managed.manages || managed.way_back.code {
            return Vec::new();
        }
        // While this is the only admin device, nothing else gets the fleet
        // back if it is lost: the banner can't be put away. Another admin
        // device is a way back too, so with one the person may.
        if managed.way_back.managers <= 1 {
            vec![FleetNotice {
                tone: Tone::Warning,
                title: "Your fleet has no recovery code".into(),
                text: format!(
                    "{} is your only admin device. If it's lost, a recovery code is the only way \
                     back in.",
                    this.upper()
                ),
                action: Some(make_code),
                dismiss_as: None,
            }]
        } else {
            vec![FleetNotice {
                tone: Tone::Warning,
                title: "Your fleet has no recovery code".into(),
                text: "If every admin device is ever lost, a recovery code is the only way back \
                       in."
                .into(),
                action: Some(make_code),
                dismiss_as: dismiss("No Recovery Code"),
            }]
        }
    }
}

/// What ends a device's wait with its own join code: the person stopping
/// it, or the code's lifetime ([`pace_cli::JOIN_CODE_LIFETIME`]), as `pace
/// join` has it; `ran_out` says which.
pub(crate) async fn join_code_lasts(
    stop: std::sync::Arc<tokio::sync::Notify>,
    ran_out: std::sync::Arc<std::sync::atomic::AtomicBool>,
) {
    tokio::select! {
        () = stop.notified() => {}
        () = tokio::time::sleep(pace_cli::JOIN_CODE_LIFETIME) => {
            ran_out.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Device, flow::FlowKind, manage::tests::Fixed};
    use pace_network::{fleet::Role, recovery::RecoveryCode};
    use std::sync::{Arc, Mutex};

    /// While the only admin device holds the only way back, the Fleet page
    /// asks for a recovery code and the banner can't be put away: someone
    /// who dismissed it and then lost the device could never get the fleet
    /// back. A second admin device is a way back too, so the person may put
    /// it away then; a code ends the asking.
    #[test]
    fn the_only_way_back_is_asked_for_until_there_is_another() {
        let dir = std::env::temp_dir().join(format!("pace-client-way-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let device = Device::open(dir.to_string_lossy().into_owned()).unwrap();
        device.set_root_store(Arc::new(Fixed(Mutex::new(None))));
        let paths = device.paths();
        pace_cli::init_at(&paths, Some("phone".into()), None).unwrap();
        let asks = |device: &Device| {
            device.fleet_notices().into_iter().find(|n| {
                n.action
                    .as_ref()
                    .is_some_and(|a| matches!(a.flow, FlowKind::MakeRecoveryCode { .. }))
            })
        };
        let only = asks(&device).expect("the only admin device is asked for a code");
        assert!(only.dismiss_as.is_none());

        let other = pace_network::Identity::generate().unwrap().fingerprint();
        pace_cli::resign(&paths, "add an admin device", |roster| {
            roster.enroll("laptop", Role::Viewer, other, None, 0)?;
            roster.members.last_mut().unwrap().admin = true;
            Ok(())
        })
        .unwrap();
        let two = asks(&device).expect("still asked, with two admin devices");
        assert!(two.dismiss_as.is_some());

        pace_cli::recovery::set_code(&paths, &RecoveryCode::from_secret([7; 18])).unwrap();
        assert!(asks(&device).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
