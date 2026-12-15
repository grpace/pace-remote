//! Where a terminal or a Files tab connects to: one computer of the
//! fleet, reached however the app reaches it. The desktop app finds a
//! computer through Tailscale's local API (`pace_cli::reach`); the phone
//! through its own resolver, as its sessions do. Everything after the
//! TCP connection (the login, the host's key checked against the roster,
//! the kept shell, SFTP) is the same code on both.

use crate::{
    client::{self, Refused},
    files::Files,
    words::{self, Ending},
};
use pace_network::{Identity, fleet::Roster};
use std::{future::Future, pin::Pin};
use tokio::net::TcpStream;

/// A future a [`Place`] returns.
pub type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A computer's SSH port, reached: what logging in needs.
pub struct Reached {
    /// Its name in the roster, which its key is checked against.
    pub name: String,
    /// The fleet's roster, which says what the computer's host key must be.
    pub roster: Roster,
    /// This device's key, which signs the login wherever it is kept.
    pub identity: Identity,
    /// The connection to its SSH port.
    pub stream: TcpStream,
}

/// One computer, as an app reaches it.
pub trait Place: Send + Sync + 'static {
    /// Its name in the fleet, as messages say it.
    fn member(&self) -> &str;
    /// Connects to its SSH port. An error is said as an [`Ending`], with
    /// whether trying again may work (a computer that is asleep, a
    /// network that dropped) or not (a computer not in the fleet).
    fn reach(&self) -> Pending<'_, Result<Reached, (Ending, bool)>>;
    /// Something the app shows changed: draw again. Called on the
    /// runtime's threads, often (every chunk of a terminal's output).
    fn changed(&self);
    /// The color a program asks for by number (the sixteen, the cube and
    /// grays, then 256 foreground, 257 background, 258 cursor), as the
    /// app draws it now.
    fn color(&self, _index: usize) -> [u8; 3] {
        [0x80, 0x80, 0x80]
    }
    /// This device's roster as it is now, read afresh: an open tab ends
    /// when it no longer lists the tab's computer ([`still_here`]).
    /// `None` when it cannot be read just now.
    fn roster_now(&self) -> Option<Roster>;
    /// A program rang the terminal's bell. The app does what Settings
    /// says; by default nothing.
    fn bell(&self) {}
}

/// Whether a tab open to `place`, logged in to the computer whose roster
/// key is `host`, may go on: this device's roster still lists that
/// computer with that key (`client::still_trusted`).
pub fn still_here(place: &dyn Place, host: Option<&pace_network::Fingerprint>) -> bool {
    client::still_trusted(place.roster_now().as_ref(), host)
}

/// Why a tab ended when this device's roster took its computer out.
pub fn removed_here(name: &str) -> Ending {
    Ending {
        removed: true,
        ..words::ending(
            format!("{name} was removed from your fleet"),
            format!(
                "Your fleet no longer lists {name}, so this device ended its session there. Add \
                 {name} again to open it."
            ),
            true,
        )
    }
}

/// Reaches `place` and starts SFTP there. An error says why in words, and
/// whether trying again may work.
pub async fn open_files(place: &dyn Place) -> Result<Files, (Ending, bool)> {
    let r = place.reach().await?;
    Files::open(r.stream, r.roster, &r.name, &r.identity)
        .await
        .map_err(|e| {
            let transient = matches!(e, Refused::Failed(_));
            (words::refused(&r.name, e), transient)
        })
}

/// Sends a kept-shell request that runs no shell (`list`, `end NAME`) to
/// `place`. An error is a title in words.
pub async fn kept_request(place: &dyn Place, request: &str) -> Result<client::Answer, String> {
    let r = place.reach().await.map_err(|(e, _)| e.title)?;
    client::kept_request(r.stream, r.roster, &r.name, &r.identity, request)
        .await
        .map_err(|e| words::refused(&r.name, e).title)
}

/// Calls the kept shell `name` on `place` by `new` from now on. An error
/// is what to tell the person.
pub async fn rename_kept(place: &dyn Place, name: &str, new: &str) -> Result<(), String> {
    let answer = kept_request(place, &format!("rename {name} {new}")).await?;
    if answer.status == 0 {
        return Ok(());
    }
    Err(words::sentence(&answer.message))
}
