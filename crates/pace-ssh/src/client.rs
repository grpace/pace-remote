//! The client side of a shell, in-process: what the desktop app's
//! terminal opens. It makes the same decisions `pace ssh` has OpenSSH
//! make through `pace ssh-known-hosts` and the agent, without either:
//!
//! - The host's key is trusted only when the roster gives that host that
//!   key ([`key::host_key_trusted`]), at every connection.
//! - It logs in with this device's key and nothing else.
//!
//! What it cannot do is said as a [`Refused`], with the host's own words
//! where the host gave a reason (a device the roster does not list, a
//! caller Tailscale turned away), so the app can show the person what to
//! change rather than "couldn't connect".

use crate::key::{self, KEY_TYPE};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use pace_network::lock::Locked;
use pace_network::{Identity, fleet::Roster};
use russh::{
    ChannelReadHalf, ChannelWriteHalf,
    client::{self, Handle, Msg},
    keys::{
        PublicKeyOrCertificate,
        ssh_key::public::{EcdsaPublicKey, KeyData},
    },
};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::net::TcpStream;

pub use russh::ChannelMsg;

/// Why a shell could not be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The machine answering showed a key the roster does not give it.
    HostKey(String),
    /// The host turned this device away: not in its roster, removed, or
    /// the host is in no fleet. The host's words.
    Device(String),
    /// The host turned the caller away before any key was tried
    /// (Tailscale says it is not the owner's device). The host's words.
    Caller(String),
    /// Anything else: the connection dropped, a protocol error.
    Failed(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::HostKey(s) | Self::Device(s) | Self::Caller(s) | Self::Failed(s) => {
                f.write_str(s)
            }
        }
    }
}

/// What the connection learned along the way, for the messages above.
#[derive(Default)]
pub(crate) struct Notes {
    /// Why the host's key was not trusted.
    host_key: Option<String>,
    /// The login banner: a host refusing a caller says why there.
    banner: Option<String>,
    /// The reason the host gave when it ended the connection.
    pub(crate) disconnect: Option<String>,
}

pub(crate) struct Client {
    roster: Roster,
    name: String,
    notes: Arc<Mutex<Notes>>,
}

/// Whether the key a host showed is the one the roster gives the host
/// `name`: its device key and no other key type, or a certificate that
/// device key signed for the key that serves the host's shells (a host
/// that is a system service keeps its device key away from them).
fn host_trusted(roster: &Roster, name: &str, key: &PublicKeyOrCertificate) -> Result<(), String> {
    let point = match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => match key.key_data() {
            KeyData::Ecdsa(e @ EcdsaPublicKey::NistP256(_)) => Some(e.as_sec1_bytes().to_vec()),
            _ => None,
        },
        PublicKeyOrCertificate::Certificate(cert) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let blob = cert
                .to_bytes()
                .map_err(|_| format!("{name} offered a certificate that can't be read"))?;
            return key::host_certificate_trusted(roster, name, &blob, now);
        }
    };
    match point {
        Some(point) => key::host_key_trusted(
            roster,
            name,
            KEY_TYPE,
            &B64.encode(key::blob_of_point(&point)),
        ),
        None => Err(format!(
            "{name} offered a computer key that isn't its device key ({KEY_TYPE})"
        )),
    }
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let verdict = host_trusted(&self.roster, &self.name, key);
        match verdict {
            Ok(()) => Ok(true),
            Err(reason) => {
                self.notes.locked().host_key = Some(reason);
                Ok(false)
            }
        }
    }

    async fn auth_banner(
        &mut self,
        banner: &str,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let banner = banner.trim();
        if !banner.is_empty() {
            self.notes.locked().banner = Some(banner.to_owned());
        }
        Ok(())
    }

    async fn disconnected(
        &mut self,
        reason: client::DisconnectReason<Self::Error>,
    ) -> Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(info) => {
                let message = info.message.trim();
                if !message.is_empty() {
                    self.notes.locked().disconnect = Some(message.to_owned());
                }
                Ok(())
            }
            client::DisconnectReason::Error(e) => Err(e),
        }
    }
}

/// A terminal's size: columns and rows, and the pixels they cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    /// Columns of text.
    pub cols: u32,
    /// Rows of text.
    pub rows: u32,
    /// The width those columns cover, in pixels.
    pub width: u32,
    /// The height those rows cover, in pixels.
    pub height: u32,
}

/// An open shell on a host, in a pseudo-terminal.
pub struct Shell {
    /// What the shell writes, and its exit.
    pub output: ChannelReadHalf,
    /// Keys, pastes and size changes.
    pub input: ChannelWriteHalf<Msg>,
    handle: Handle<Client>,
    notes: Arc<Mutex<Notes>>,
}

impl Shell {
    /// The reason the host gave for ending the connection, if it gave one
    /// ("SSH was turned off on studio").
    pub fn host_said(&self) -> Option<String> {
        self.notes.locked().disconnect.clone()
    }

    /// Ends the connection, saying the person closed it.
    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "closed", "en")
            .await;
    }

    /// Whether the connection under this shell has ended.
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }
}

/// A logged-in connection to a host.
pub(crate) struct Connected {
    pub(crate) handle: Handle<Client>,
    pub(crate) notes: Arc<Mutex<Notes>>,
}

pub(crate) fn failed(what: &str, e: &dyn std::fmt::Display) -> Refused {
    Refused::Failed(format!("{what}: {e}"))
}

/// The host's reason for refusing, when it gave one.
pub(crate) fn refused_here(notes: &Mutex<Notes>) -> Option<Refused> {
    let notes = notes.locked();
    if let Some(reason) = &notes.disconnect {
        Some(Refused::Device(reason.clone()))
    } else {
        notes.banner.clone().map(Refused::Caller)
    }
}

/// This device's key signing an SSH login wherever the key is kept: the
/// part of a login russh would do itself with a key it held.
struct Login<'a>(&'a Identity);

impl russh::Signer for Login<'_> {
    type Error = russh::AgentAuthError;

    async fn auth_sign(
        &mut self,
        _key: &russh::keys::agent::AgentIdentity,
        _hash_alg: Option<russh::keys::HashAlg>,
        mut to_sign: Vec<u8>,
    ) -> Result<Vec<u8>, Self::Error> {
        // As an ssh-agent answers: what was signed, then the signature.
        let signature = key::DeviceKey::of(self.0)
            .sign(&to_sign)
            .map_err(|_| russh::AgentAuthError::Key(russh::keys::Error::CouldNotReadKey))?;
        key::put_string(&mut to_sign, &signature);
        Ok(to_sign)
    }
}

/// Logs in to the roster's host `name` over `stream` with this device's
/// key, which signs where it is kept.
pub(crate) async fn connect(
    stream: TcpStream,
    roster: Roster,
    name: &str,
    identity: &Identity,
    window: Option<u32>,
) -> Result<Connected, Refused> {
    if roster.holds_back(&identity.fingerprint()) {
        let why = pace_network::exchange::HOST_ONLY_REASON;
        return Err(Refused::Device(why.to_owned()));
    }
    let key = russh::keys::PublicKey::from_bytes(&key::DeviceKey::of(identity).public_blob())
        .map_err(|e| failed("the device key can't sign an SSH login", &e))?;
    let config = client::Config {
        client_id: russh::SshId::Standard("SSH-2.0-PaceRemote".into()),
        // A dropped tailnet path is found within about 20 seconds, not at
        // the next keystroke, so a kept shell's tab can reconnect.
        keepalive_interval: Some(Duration::from_secs(5)),
        keepalive_max: 3,
        nodelay: true,
        // A computer that is a system service keeps its device key away
        // from its shells, and proves the key that serves them with a
        // certificate. russh offers none unless asked; `host_trusted`
        // checks it against the roster.
        preferred: russh::Preferred {
            host_key_certificates: std::borrow::Cow::Borrowed(&[russh::keys::Algorithm::Ecdsa {
                curve: russh::keys::EcdsaCurve::NistP256,
            }]),
            ..russh::Preferred::DEFAULT
        },
        ..Default::default()
    };
    let config = match window {
        Some(window_size) => client::Config {
            window_size,
            ..config
        },
        None => config,
    };
    let notes: Arc<Mutex<Notes>> = Arc::default();
    let handler = Client {
        roster,
        name: name.to_owned(),
        notes: notes.clone(),
    };
    let _ = stream.set_nodelay(true);
    let mut handle = match client::connect_stream(Arc::new(config), stream, handler).await {
        Ok(handle) => handle,
        Err(e) => {
            if let Some(reason) = notes.locked().host_key.take() {
                return Err(Refused::HostKey(reason));
            }
            return Err(failed(
                &format!("{name} didn't complete SSH's handshake"),
                &e,
            ));
        }
    };

    // Any user name: sessions run as the user the host runs as.
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "pace".to_owned());
    let auth = handle
        .authenticate_publickey_with(user, key, None, &mut Login(identity))
        .await;
    match auth {
        Ok(result) if result.success() => Ok(Connected { handle, notes }),
        Ok(_) => Err(refused_here(&notes)
            .unwrap_or_else(|| Refused::Device(format!("{name} didn't accept this device's key")))),
        Err(e) => {
            Err(refused_here(&notes)
                .unwrap_or_else(|| failed(&format!("{name} ended the login"), &e)))
        }
    }
}

impl Connected {
    pub(crate) async fn channel(&self, name: &str) -> Result<russh::Channel<Msg>, Refused> {
        // A device the roster refuses is let through the signature check
        // and then told why with a disconnect (see the server), so a
        // channel that will not open usually has a reason on its way.
        match self.handle.channel_open_session().await {
            Ok(channel) => Ok(channel),
            Err(e) => {
                for _ in 0..20 {
                    if self.notes.locked().disconnect.is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(refused_here(&self.notes)
                    .unwrap_or_else(|| failed(&format!("{name} wouldn't open a shell"), &e)))
            }
        }
    }
}

/// Waits for the host's answer to a request sent with a reply wanted.
pub(crate) async fn answer(channel: &mut russh::Channel<Msg>) -> bool {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return true,
            Some(ChannelMsg::Failure) | Some(ChannelMsg::Close) | None => return false,
            Some(_) => {}
        }
    }
}

/// Opens a kept shell ([`crate::kept`]) on the roster's host `name` over
/// `stream` (already connected to its SSH port), logging in with this
/// device's key. `verb` is `new`,
/// `attach` or `open`, and `shell` the kept shell's name. `term` is the
/// terminal type the shell is told (`TERM`). A new shell starts in the
/// folder `dir` when the host has it (Open in Terminal), else in its
/// user's home.
#[allow(clippy::too_many_arguments)]
pub async fn open_shell(
    stream: TcpStream,
    roster: Roster,
    name: &str,
    identity: &Identity,
    term: &str,
    size: Size,
    (verb, shell): (&str, &str),
    dir: Option<&str>,
) -> Result<Shell, Refused> {
    let connected = connect(stream, roster, name, identity, None).await?;
    let setup = async |channel: &russh::Channel<Msg>| -> Result<(), russh::Error> {
        channel
            .request_pty(
                false,
                term,
                size.cols,
                size.rows,
                size.width,
                size.height,
                &[],
            )
            .await?;
        // The host accepts COLORTERM, as OpenSSH's usual AcceptEnv does LANG.
        channel.set_env(false, "COLORTERM", "truecolor").await?;
        if let Ok(lang) = std::env::var("LANG") {
            channel.set_env(false, "LANG", lang).await?;
        }
        if let Some(dir) = dir {
            channel.set_env(false, crate::START_DIR, dir).await?;
        }
        Ok(())
    };
    let mut channel = connected.channel(name).await?;
    let asked = async {
        setup(&channel).await?;
        channel
            .request_subsystem(true, format!("{} {verb} {shell}", crate::kept::SUBSYSTEM))
            .await
    };
    if let Err(e) = asked.await {
        return Err(refused_here(&connected.notes)
            .unwrap_or_else(|| failed(&format!("{name} wouldn't start a shell"), &e)));
    }
    if !answer(&mut channel).await {
        return Err(refused_here(&connected.notes)
            .unwrap_or_else(|| Refused::Failed(format!("{name} wouldn't start a shell"))));
    }
    let (output, input) = channel.split();
    Ok(Shell {
        output,
        input,
        handle: connected.handle,
        notes: connected.notes,
    })
}

/// What a kept-shell request that runs no shell (`list`, `end`) answered.
#[derive(Debug, Clone, Default)]
pub struct Answer {
    /// Its exit status: 0, or one of [`crate::kept::code`].
    pub status: u32,
    /// What the request printed (`list` prints JSON, [`crate::kept::ListReply`]).
    pub output: Vec<u8>,
    /// The host's message (`kept-shell: ` taken off).
    pub message: String,
}

/// Longest a kept-shell request that runs no shell may take, from the
/// login to the end of the answer.
pub const KEPT_REQUEST_TIME: Duration = Duration::from_secs(20);

/// Most bytes of such an answer: a list of a computer's kept shells is a
/// few hundred bytes each, and a computer keeps a handful.
pub const KEPT_ANSWER_MAX: usize = 256 << 10;

/// Sends a kept-shell request that runs no shell, such as `list` or
/// `end NAME`, and gathers its answer: bounded in time and in size, so a
/// computer that answers without end, or not at all, costs the device
/// that asked neither its memory nor a request that never returns.
pub async fn kept_request(
    stream: TcpStream,
    roster: Roster,
    name: &str,
    identity: &Identity,
    request: &str,
) -> Result<Answer, Refused> {
    let asked = kept_request_once(stream, roster, name, identity, request);
    match tokio::time::timeout(KEPT_REQUEST_TIME, asked).await {
        Ok(answer) => answer,
        Err(_) => Err(Refused::Failed(format!(
            "{name} didn't answer within {} seconds",
            KEPT_REQUEST_TIME.as_secs()
        ))),
    }
}

async fn kept_request_once(
    stream: TcpStream,
    roster: Roster,
    name: &str,
    identity: &Identity,
    request: &str,
) -> Result<Answer, Refused> {
    let connected = connect(stream, roster, name, identity, None).await?;
    let mut ch = connected.channel(name).await?;
    if let Err(e) = ch
        .request_subsystem(true, format!("{} {request}", crate::kept::SUBSYSTEM))
        .await
    {
        return Err(failed(&format!("{name} wouldn't answer"), &e));
    }
    if !answer(&mut ch).await {
        return Err(Refused::Failed(format!("{name} wouldn't answer")));
    }
    let mut out = Answer::default();
    let mut message = Vec::new();
    while let Some(msg) = ch.wait().await {
        match msg {
            ChannelMsg::Data { data } => out.output.extend_from_slice(&data),
            ChannelMsg::ExtendedData { data, .. } => message.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => out.status = exit_status,
            ChannelMsg::Close => break,
            _ => {}
        }
        if out.output.len() + message.len() > KEPT_ANSWER_MAX {
            let _ = connected
                .handle
                .disconnect(russh::Disconnect::ByApplication, "too long", "en")
                .await;
            return Err(Refused::Failed(format!(
                "{name} answered with more than a kept-shell answer holds ({} KiB)",
                KEPT_ANSWER_MAX >> 10
            )));
        }
    }
    let _ = connected
        .handle
        .disconnect(russh::Disconnect::ByApplication, "done", "en")
        .await;
    out.message = kept_message(&String::from_utf8_lossy(&message)).unwrap_or_default();
    Ok(out)
}

/// The host's message in a kept-shell request's error stream, if that is
/// what `text` is: the words after `kept-shell: `.
pub fn kept_message(text: &str) -> Option<String> {
    let at = text.find("kept-shell: ")?;
    Some(text[at + "kept-shell: ".len()..].trim().to_owned())
}

/// Whether a connection already open to the computer whose roster key is
/// `host` may go on, by this device's roster as it is `now`. A connection
/// is checked against the roster as it logs in; this is the same check
/// for one that is open when this device's roster changes. The computer
/// ends its sessions itself once it learns it was removed, but it may not
/// learn for a long while (it did not answer when the admin device told
/// it, and no other member has met it since): this device knows at once,
/// so its own tabs end at once. With no roster to read (`now` is `None`)
/// or no key to judge, it goes on: a roster that cannot be read for a
/// moment is not a removal.
pub fn still_trusted(now: Option<&Roster>, host: Option<&pace_network::Fingerprint>) -> bool {
    match (now, host) {
        (Some(now), Some(host)) => now.trusts_host(host),
        _ => true,
    }
}

/// The roster's key for the host `name`: the key a connection to it was
/// judged against, and is judged against again ([`still_trusted`]).
pub fn host_key(roster: &Roster, name: &str) -> Option<pace_network::Fingerprint> {
    roster.member(name).and_then(|m| m.host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::fleet::Role;

    /// An open terminal or Files tab ends when this device's roster
    /// removes its computer, or replaces that computer's key; not when the
    /// roster cannot be read, or another member changes.
    #[test]
    fn an_open_tab_ends_when_its_computer_is_removed_here() {
        let desk = Identity::generate().unwrap().fingerprint();
        let other = Identity::generate().unwrap().fingerprint();
        let mut roster = Roster::new();
        roster.enroll("desk", Role::Host, desk, None, 0).unwrap();
        roster.enroll("other", Role::Host, other, None, 0).unwrap();
        let host = host_key(&roster, "desk");
        assert_eq!(host, Some(desk));
        assert!(still_trusted(Some(&roster), host.as_ref()));
        assert!(still_trusted(None, host.as_ref()));

        let mut without_other = roster.clone();
        without_other.remove("other");
        assert!(still_trusted(Some(&without_other), host.as_ref()));

        let mut removed = roster.clone();
        removed.remove("desk");
        assert!(!still_trusted(Some(&removed), host.as_ref()));

        // Taken out and enrolled again with a new key under the same
        // name: the connection made with the old key is over too.
        let new = Identity::generate().unwrap().fingerprint();
        removed.enroll("desk", Role::Host, new, None, 0).unwrap();
        assert!(!still_trusted(Some(&removed), host.as_ref()));
    }

    /// A device key as russh shows a host's key to the client.
    fn shown(identity: &Identity) -> PublicKeyOrCertificate {
        let key = crate::host_key(identity).expect("a device key");
        PublicKeyOrCertificate::PublicKey {
            key: key.public_key().clone(),
            hash_alg: None,
        }
    }

    #[test]
    fn the_terminal_trusts_only_the_rosters_host_key() {
        let host = Identity::generate().unwrap();
        let impostor = Identity::generate().unwrap();
        let mut roster = Roster::new();
        roster
            .enroll("desk", Role::Host, host.fingerprint(), None, 0)
            .unwrap();

        assert!(host_trusted(&roster, "desk", &shown(&host)).is_ok());
        // Another key at desk's address, or desk's key under another name.
        assert!(host_trusted(&roster, "desk", &shown(&impostor)).is_err());
        assert!(host_trusted(&roster, "other", &shown(&host)).is_err());
        // Removed from the fleet: no longer trusted.
        roster.remove("desk");
        assert!(host_trusted(&roster, "desk", &shown(&host)).is_err());
    }
}
