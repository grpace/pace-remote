//! The shell holder: a small process of its own that holds a computer's
//! kept shells, so that they, and what runs in them, outlive the host.
//!
//! A kept shell is a pseudo-terminal, the shell running in it and a mirror
//! of its screen. Held in the host, all three ended whenever the host did:
//! an update, a service starting again, a crash. So the host hands them to
//! `pace-host shells`, which is started outside the host's own service
//! ([`crate::Launch`]) and does nothing else, and the host becomes one
//! of its callers: it asks the holder to start a shell, to attach a
//! connection to one, to list them and to end them, over a channel only
//! the two can use.
//!
//! **Who may reach the holder: the same account on the same computer, and
//! no one else** ([`may_reach`]). On Unix the channel is a socket in a
//! folder only the account can enter, and each side asks the kernel which
//! user is at the other end before it says a word. On Windows it is a named
//! pipe whose access list holds that one account, that refuses callers
//! from the network, and whose server each caller checks the same way.
//!
//! **The holder decides nothing about who may use a shell.** It has no
//! key, reads no roster and listens on no network. Which device
//! may start, attach to, list or end a shell is decided by the host, as it
//! always was, at every request ([`crate::kept::may_use`]), and written to
//! the audit log before it happens. What the holder is told about a shell
//! (the fleet it was opened in, the device that opened it) it keeps as
//! words and hands back when the host asks, so that a host that has just
//! started knows whose each shell is and can end the ones whose device or
//! fleet went away while it was down.
//!
//! What the holder does by itself, since nobody else is there to: it ends
//! a shell no device has been attached to for the hours the host named
//! when it last spoke, and it exits once it holds nothing and no host has
//! been connected for a little while.
//!
//! Where no holder can be started, the shells are held in the host as
//! before, by the same code (`Shells`, reached through a pipe in memory
//! instead of a socket), and `pace doctor` says which it is.

pub(crate) mod client;
mod mirror;
pub(crate) mod os;
pub(crate) mod shells;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(crate) use crate::hold::shells::Shells;

/// The version of what the host and the holder say to each other. A host
/// that finds a holder speaking another asks it to retire (`Ask::Retire`)
/// and starts its own: the shells it held end, and each is told why.
pub const PROTOCOL: u32 = 1;

/// The largest message either side sends: a screen's replay is the biggest
/// (10,000 lines of scrollback).
const MAX_FRAME: usize = 64 << 20;

/// A terminal's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Size {
    pub cols: u16,
    pub rows: u16,
    pub px_w: u16,
    pub px_h: u16,
}

/// What a host asks the holder to start.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Start {
    pub name: String,
    pub term: String,
    pub size: Size,
    /// The folder the shell starts in ([`crate::names`] text).
    pub cwd: String,
    /// The shell's whole environment: the host's own, so a shell is the
    /// same however its holder was started.
    pub env: Vec<(String, String)>,
    /// The fleet it is opened in, and the device that opens it (its key's
    /// fingerprint and its name in the roster): kept as words, for the
    /// host to read back.
    pub fleet: String,
    pub owner: String,
    pub owner_name: String,
    /// At most this many: refused when this many run already.
    pub max: usize,
    /// The host's name, for the words of a refusal.
    pub host: String,
}

/// What the host asks. `Hello` and `Retire` never change, so that any
/// host can retire any holder; a change to the rest raises [`PROTOCOL`].
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Ask {
    Hello {
        protocol: u32,
    },
    /// End every shell and exit.
    Retire {
        why: String,
    },
    List,
    Start(Box<Start>),
    /// Attach this connection to a shell: after [`Reply::Attached`] the
    /// screen comes as bytes, then the shell's output; the connection
    /// carries the keys typed, and [`Ask::Resize`].
    Attach {
        name: String,
        size: Size,
        /// The attaching device's name, for what another device is told
        /// when this one's size is in use.
        device: String,
    },
    Resize {
        size: Size,
    },
    End {
        name: String,
        why: String,
    },
    /// Calls the shell `name` by `new` from now on.
    Rename {
        name: String,
        new: String,
    },
    /// Ends every shell (of one fleet, or all).
    EndAll {
        fleet: Option<String>,
        why: String,
    },
    /// Why the shell of this name is gone, if the holder remembers.
    Gone {
        name: String,
    },
    /// Hours an unattached shell lives.
    Hours {
        hours: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Reply {
    Hello(Hello),
    Done,
    Listing {
        shells: Vec<Held>,
    },
    Attached {
        nudge: bool,
    },
    /// The shell ended: its exit status, and why when it was ended.
    Ended {
        status: u32,
        why: Option<String>,
    },
    Why {
        why: Option<String>,
    },
    /// Whether a shell of that name was there to end.
    Found {
        found: bool,
    },
    /// A note for the device on this attached connection.
    Note(crate::kept::Note),
    /// The request was turned down: a [`crate::kept::code`] and the words.
    Failed {
        code: u32,
        why: String,
    },
}

/// What a holder says of itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hello {
    /// The [`PROTOCOL`] it speaks.
    pub protocol: u32,
    /// The version of the program holding the shells: an update replaces
    /// the host, and the holder goes on as it was.
    pub version: String,
    /// Its process id.
    pub pid: u32,
    /// Since when it has run, in Unix seconds.
    pub since: u64,
}

/// One held shell: what `list` reports, and whose it is.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Held {
    pub listed: crate::kept::Listed,
    pub fleet: String,
    pub owner: String,
}

// ---------------------------------------------------------------------
// Who may reach the holder.

/// An account on this computer, as the system names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Account {
    /// A Unix user ID.
    Uid(u32),
    /// A Windows security identifier, as text (`S-1-5-21-…`).
    Sid(String),
}

/// Why the other end of the holder's channel is not answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOwner {
    /// The system did not say who is there.
    Unknown,
    /// Another account, the administrator's included.
    Other(Account),
}

impl std::fmt::Display for NotOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unknown => f.write_str("the system doesn't say which account is there"),
            Self::Other(Account::Uid(uid)) => write!(f, "it is user {uid}, not this account"),
            Self::Other(Account::Sid(sid)) => write!(f, "it is {sid}, not this account"),
        }
    }
}

/// Whether the account at the other end of the holder's channel is
/// answered: only the very account this side runs as. Both sides ask it:
/// the holder of each caller, so nobody else types into a shell or reads
/// one; and the host of the holder, so nobody else can stand where the
/// holder is expected and be handed what a person types.
///
/// An administrator's account is another account. It could read the
/// shell's memory anyway; it is not handed the shell.
pub fn may_reach(own: &Account, peer: Option<&Account>) -> Result<(), NotOwner> {
    match peer {
        None => Err(NotOwner::Unknown),
        Some(peer) if peer == own => Ok(()),
        Some(peer) => Err(NotOwner::Other(peer.clone())),
    }
}

/// The account this program runs as.
pub fn own_account() -> std::io::Result<Account> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no arguments and cannot fail.
        Ok(Account::Uid(unsafe { libc::getuid() }))
    }
    #[cfg(windows)]
    {
        pace_network::current_user_sid().map(Account::Sid)
    }
}

/// Where the holder for the fleet folder `scope` listens: one holder for
/// each account and each fleet folder, so two hosts on one computer (a
/// stand-in fleet's, say) never share one. Every spelling of the folder
/// names the same holder, as for the ssh-agent ([`crate::agent`]).
pub fn place(scope: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let scope = std::path::absolute(scope).unwrap_or_else(|_| scope.to_path_buf());
    let tag = hex::encode(&Sha256::digest(scope.to_string_lossy().as_bytes())[..6]);
    #[cfg(windows)]
    {
        PathBuf::from(format!(r"\\.\pipe\pace-remote-shells-{tag}"))
    }
    #[cfg(not(windows))]
    {
        // The runtime directory (Linux) belongs to the user alone and is
        // cleared at sign-out, as the shells are. Elsewhere a folder of
        // its own beside the fleet's, made for this account only; a
        // socket's path must stay under about 100 bytes, so where that
        // one is too long, a folder in `/tmp` named for the account,
        // checked to be this account's before it is used
        // ([`private_dir`]).
        let name = format!("shells-{tag}.sock");
        if let Some(dir) = dirs::runtime_dir() {
            return dir.join("pace-remote").join(name);
        }
        let beside = scope.parent().unwrap_or(&scope).join("shells").join(&name);
        if beside.as_os_str().len() <= 96 {
            return beside;
        }
        shared_dir().join(name)
    }
}

/// The folder for a holder's socket where the fleet's own folder is too
/// deep for one: named by the account, in `/tmp` itself and not wherever
/// this program's environment says temporary files go, so every program
/// the account runs finds the same one.
#[cfg(unix)]
fn shared_dir() -> PathBuf {
    // SAFETY: getuid has no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    PathBuf::from(format!("/tmp/pace-remote-{uid}"))
}

/// Every place a holder of this account's may be listening now, whatever
/// fleet folder it was started for: for ending them all (an uninstall).
pub(crate) fn places() -> Vec<PathBuf> {
    // Windows lists its named pipes as a folder's files.
    #[cfg(windows)]
    let dirs = [PathBuf::from(r"\\.\pipe\")];
    #[cfg(unix)]
    let dirs = {
        let mut dirs = vec![shared_dir()];
        if let Some(dir) = dirs::runtime_dir() {
            dirs.push(dir.join("pace-remote"));
        }
        if let Ok(root) = pace_network::standin::data_root() {
            dirs.push(root.join("shells"));
        }
        dirs
    };
    let mut found = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let ours = if cfg!(windows) {
                name.starts_with("pace-remote-shells-")
            } else {
                name.starts_with("shells-") && name.ends_with(".sock")
            };
            if ours {
                found.push(dir.join(&*name));
            }
        }
    }
    found
}

/// Makes the folder a holder's socket is in, for this account alone, and
/// refuses one that is not: a folder someone else made there first, or a
/// link to one.
#[cfg(unix)]
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Its parent is the fleet's own folder's, or the runtime
            // directory: made the ordinary way.
            if let Some(parent) = dir.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        }
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    // SAFETY: getuid has no arguments and cannot fail.
    let uid = unsafe { libc::getuid() };
    if !meta.is_dir() || meta.uid() != uid {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{} isn't a folder of this account's own, so no shell is held there",
                dir.display()
            ),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------
// The channel: one message after another, each a length, a kind and its
// bytes. Words are JSON; what a terminal prints and what is typed into it
// travel as they are.

/// Either end of the holder's channel.
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub(crate) enum Frame<T> {
    Words(T),
    Bytes(Vec<u8>),
}

const WORDS: u8 = 0;
const BYTES: u8 = 1;

pub(crate) async fn send_words<W: AsyncWrite + Unpin, T: Serialize>(
    to: &mut W,
    words: &T,
) -> std::io::Result<()> {
    let body = serde_json::to_vec(words).map_err(std::io::Error::other)?;
    send(to, WORDS, &body).await
}

pub(crate) async fn send_bytes<W: AsyncWrite + Unpin>(
    to: &mut W,
    bytes: &[u8],
) -> std::io::Result<()> {
    send(to, BYTES, bytes).await
}

async fn send<W: AsyncWrite + Unpin>(to: &mut W, kind: u8, body: &[u8]) -> std::io::Result<()> {
    let mut head = [0u8; 5];
    head[..4].copy_from_slice(&(body.len() as u32).to_le_bytes());
    head[4] = kind;
    to.write_all(&head).await?;
    to.write_all(body).await?;
    to.flush().await
}

/// The next message; `None` when the other side has closed.
pub(crate) async fn recv<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(
    from: &mut R,
) -> std::io::Result<Option<Frame<T>>> {
    let mut head = [0u8; 5];
    match from.read_exact(&mut head).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        // A Windows pipe whose other end closed.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(head[..4].try_into().expect("four bytes")) as usize;
    if len > MAX_FRAME {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "a message too large for the shell holder's channel",
        ));
    }
    let mut body = vec![0u8; len];
    from.read_exact(&mut body).await?;
    match head[4] {
        WORDS => serde_json::from_slice(&body)
            .map(|words| Some(Frame::Words(words)))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e)),
        BYTES => Ok(Some(Frame::Bytes(body))),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "an unknown kind of message on the shell holder's channel",
        )),
    }
}

/// The next message, which must be words.
pub(crate) async fn recv_words<R: AsyncRead + Unpin, T: for<'de> Deserialize<'de>>(
    from: &mut R,
) -> std::io::Result<T> {
    match recv(from).await? {
        Some(Frame::Words(words)) => Ok(words),
        Some(Frame::Bytes(_)) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bytes where the shell holder's channel carries words",
        )),
        None => Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "the shell holder's channel closed",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Who may reach the shells' holder, and whom a host takes for it: the
    /// same account, as the system names it, and nobody else. Not another
    /// user of the computer, not its administrator, not a caller the
    /// system cannot name. Every caller of the holder and every holder a
    /// host finds is put to this before a byte of a shell passes.
    #[test]
    fn only_the_same_account_reaches_the_holder() {
        let me = Account::Uid(1000);
        assert_eq!(may_reach(&me, Some(&Account::Uid(1000))), Ok(()));
        // Another person signed in to the same computer.
        assert_eq!(
            may_reach(&me, Some(&Account::Uid(1001))),
            Err(NotOwner::Other(Account::Uid(1001)))
        );
        // The administrator, and the account a system service runs as.
        assert_eq!(
            may_reach(&me, Some(&Account::Uid(0))),
            Err(NotOwner::Other(Account::Uid(0)))
        );
        // Nobody the system can name.
        assert_eq!(may_reach(&me, None), Err(NotOwner::Unknown));

        let me = Account::Sid("S-1-5-21-1-2-3-1001".into());
        assert_eq!(may_reach(&me, Some(&me.clone())), Ok(()));
        // Another user, the system account, the administrators' group.
        for other in ["S-1-5-21-1-2-3-1002", "S-1-5-18", "S-1-5-32-544"] {
            assert!(may_reach(&me, Some(&Account::Sid(other.into()))).is_err());
        }
        // A name of another kind is never the same account.
        assert!(may_reach(&me, Some(&Account::Uid(1001))).is_err());
        assert_eq!(may_reach(&me, None), Err(NotOwner::Unknown));
    }

    /// A message arrives as it was sent, words and bytes, and a channel
    /// that closes between two messages says so plainly.
    #[tokio::test]
    async fn messages_cross_the_channel_whole() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let sent = tokio::spawn(async move {
            send_words(
                &mut a,
                &Ask::Gone {
                    name: "build".into(),
                },
            )
            .await
            .unwrap();
            send_bytes(&mut a, &[0, 159, 146, 150, 255]).await.unwrap();
        });
        match recv::<_, Ask>(&mut b).await.unwrap() {
            Some(Frame::Words(Ask::Gone { name })) => assert_eq!(name, "build"),
            _ => panic!("the words did not arrive"),
        }
        match recv::<_, Ask>(&mut b).await.unwrap() {
            Some(Frame::Bytes(bytes)) => assert_eq!(bytes, [0, 159, 146, 150, 255]),
            _ => panic!("the bytes did not arrive"),
        }
        sent.await.unwrap();
        assert!(recv::<_, Ask>(&mut b).await.unwrap().is_none());
    }
}
