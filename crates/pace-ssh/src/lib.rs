//! SSH and SFTP for a fleet, with the keys the fleet already has.
//!
//! A device key is a P-256 key, which SSH calls `ecdsa-sha2-nistp256`, so
//! no new secret is made for SSH:
//!
//! - The host (`pace share now --ssh`) serves SSH with its device key as
//!   the host key, and admits a client whose key the roster lists as a
//!   viewing device ([`start`], [`key::admit`]).
//! - The client side (`pace ssh`, `pace ssh --setup`) signs with the
//!   viewer's device key through a small ssh-agent ([`agent`]), so the
//!   private key never lands in `~/.ssh`, and checks a host's key against
//!   the roster ([`key::host_key_trusted`]), so there is no
//!   trust-on-first-use prompt.
//! - The desktop app's terminal opens a shell in-process ([`client`]),
//!   with the same key and the same check of the host's key, and keeps it
//!   on the host across a closed tab, a sleeping laptop or a changed
//!   network ([`kept`]). Its file list opens SFTP the same way
//!   ([`files`]); a file whose name is not UTF-8 travels as text both
//!   sides can read ([`names`]).
//! - What an app does with those, the same on every app ([`terminal`],
//!   [`transfers`], [`words`], with the `session` feature): a kept
//!   shell's tab with the terminal's state machine, keys and pastes, and
//!   downloads and uploads that resume. Each app reaches the computer its
//!   own way ([`place::Place`]) and draws its own screen: the desktop app
//!   and the phone (`pace-client`) run the same code.
//! - Each login is recorded in the host's audit log ([`gate`]).
//! - A kept shell is held by a process of its own beside the host
//!   ([`hold`]), so it outlives the host's restarts; who may use it stays
//!   the host's decision.

/// What a host says as it ends an SSH login because the person at that
/// computer chose Disconnect on its connected sign. A terminal that hears
/// it stays ended instead of reconnecting.
pub const DISCONNECTED_HERE: &str = "Someone at this computer disconnected this device";

pub mod agent;
#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub mod files;
#[cfg(feature = "server")]
pub mod gate;
#[cfg(feature = "server")]
pub mod hold;
#[cfg(all(windows, feature = "server"))]
mod job;
pub mod kept;
pub mod key;
pub mod mark;
pub mod names;
#[cfg(feature = "server")]
pub mod notice;
#[cfg(any(feature = "server", feature = "session"))]
pub mod osc;
#[cfg(windows)]
mod own_pipe;
#[cfg(feature = "session")]
pub mod place;
#[cfg(feature = "server")]
mod server;
#[cfg(feature = "server")]
mod sftp;
#[cfg(feature = "session")]
pub mod terminal;
pub mod times;
#[cfg(feature = "session")]
pub mod transfers;
#[cfg(feature = "session")]
pub mod words;

#[cfg(feature = "server")]
pub use hold::client::{
    Standing, hold_with, retire as retire_shell_holder, retire_all as retire_shell_holders,
    run as hold_shells, standing as shell_holder,
};
#[cfg(feature = "server")]
pub use hold::os::Launch;
#[cfg(all(feature = "server", windows))]
pub use hold::os::{
    TASK_PREFIX as SHELL_HOLDER_TASKS, hide_console as hide_shell_holder_console,
    remove_task as remove_shell_holder_task,
};
#[cfg(feature = "server")]
pub use kept::host::{end_all as end_kept_shells, end_all_in as end_kept_shells_in};
#[cfg(feature = "server")]
pub use server::{Behalf, Server, SshArgs, start, start_for};

/// The host's SSH port: TCP, beside the stream's UDP 47600. 22 would need
/// privileges and is often taken by the system's own SSH server.
pub const DEFAULT_PORT: u16 = 47601;

/// The variable a client sets to start a shell in a folder of its choice
/// (the app's Open in Terminal); a host that does not know it starts the
/// shell at home. A client that may open a shell may `cd` anywhere its
/// user can, so this lets it do nothing more.
pub const START_DIR: &str = "PACE_REMOTE_DIR";

/// A host's device key as the key its SSH server holds. A host's key is
/// always kept where the host can read it (`pace_network::KeyUse::Host`);
/// a key held in hardware cannot serve, and says so.
#[cfg(any(feature = "server", all(test, feature = "client")))]
fn host_key(identity: &pace_network::Identity) -> Result<russh::keys::PrivateKey, String> {
    let der = identity.pkcs8_der().ok_or_else(|| {
        format!(
            "this key is kept {}, and an SSH server has to hold its host key itself",
            identity.kept().store.says()
        )
    })?;
    russh::keys::decode_secret_key(&pace_network::keystore::pem_of(der), None)
        .map_err(|e| format!("the device key can't serve as an SSH host key: {e}"))
}
