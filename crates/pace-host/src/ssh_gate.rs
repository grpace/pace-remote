//! What the host's SSH server records (`pace_ssh::gate`): each device's
//! login, and its use of a kept shell, in the audit log under the
//! device's name. Who may log in is the roster's word
//! (`pace_ssh::key::admit`).

use pace_network::{Fingerprint, fleet::FleetDir};
use pace_ssh::gate::{Caller, Recorder};
use std::sync::Arc;

/// The recorder the SSH server tells.
pub struct Gate {
    pub record: Arc<crate::witness::Record>,
    pub fleet: FleetDir,
}

impl Recorder for Gate {
    fn device(&self, key: Fingerprint, caller: &Caller, action: &str, detail: &str) {
        self.record
            .device(&self.fleet, key, &caller.label, action, detail);
    }
}
