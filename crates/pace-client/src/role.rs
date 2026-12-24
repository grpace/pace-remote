//! A device's role in its fleet: what it may do to the others. Every app
//! says it the same way: a badge on the device's card, the choice in Add a
//! Device and in Device Access.

use crate::flow::{Block, RadioOption};
use pace_network::fleet::Member;

/// What a device may do in its fleet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FleetRole {
    /// Holds the fleet key: opens the computers and changes the fleet.
    Admin,
    /// Opens the computers.
    Standard,
    /// A computer the others open, which opens none of them.
    HostOnly,
}

/// How a role is said.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoleWords {
    /// Its name, in Title Case.
    pub label: String,
    /// What it means, in a sentence.
    pub about: String,
    /// Whether a card carries a badge for it. Standard has none, so the
    /// ones that differ stand out.
    pub badge: bool,
}

/// How `role` is said, on every platform.
#[uniffi::export]
pub fn role_words(role: FleetRole) -> RoleWords {
    RoleWords {
        label: role.label().to_owned(),
        about: role.about().to_owned(),
        badge: role != FleetRole::Standard,
    }
}

impl FleetRole {
    /// The role `member` has.
    pub fn of(member: &Member) -> Self {
        if member.is_host_only() {
            Self::HostOnly
        } else if member.admin {
            Self::Admin
        } else {
            Self::Standard
        }
    }

    /// Its name, in Title Case.
    pub fn label(self) -> &'static str {
        match self {
            Self::Admin => "Admin",
            Self::Standard => "Standard",
            Self::HostOnly => "Host Only",
        }
    }

    /// What it means, in a sentence.
    pub fn about(self) -> &'static str {
        match self {
            Self::Admin => {
                "Opens your computers and changes your fleet: who is in it, their names, roles and \
                 groups."
            }
            Self::Standard => "Opens your computers, and can't change your fleet.",
            Self::HostOnly => {
                "Your devices open it. It can't open them or change your fleet, so it suits a \
                 computer other people use."
            }
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Admin => "role:admin",
            Self::Standard => "role:standard",
            Self::HostOnly => "role:host-only",
        }
    }

    /// The role whose option was pressed.
    pub(crate) fn pressed(id: &str) -> Option<Self> {
        [Self::Admin, Self::Standard, Self::HostOnly]
            .into_iter()
            .find(|role| role.id() == id)
    }

    /// `roles` as one choice, `chosen` picked. `badge` marks one of them
    /// ("Current"), and `enabled` says which may be picked now.
    pub(crate) fn choice(
        roles: &[Self],
        chosen: Self,
        badge: Option<(Self, &str)>,
        enabled: impl Fn(Self) -> bool,
    ) -> Block {
        Block::RadioGroup {
            id: "role".into(),
            selected: chosen.id().into(),
            options: roles
                .iter()
                .map(|role| RadioOption {
                    id: role.id().into(),
                    label: role.label().into(),
                    detail: role.about().into(),
                    badge: badge
                        .filter(|(on, _)| on == role)
                        .map(|(_, word)| word.to_owned())
                        .unwrap_or_default(),
                    enabled: enabled(*role),
                })
                .collect(),
        }
    }
}
