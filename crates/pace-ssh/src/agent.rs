//! A minimal ssh-agent that signs with this device's key, so `ssh`, `scp`,
//! `rsync`, Git and editors can log in to fleet hosts without the private
//! key ever being copied into `~/.ssh`.
//!
//! It answers two requests: list identities (one: the device key) and sign
//! with it. Everything else (adding keys, locking, extensions) is refused,
//! which OpenSSH handles.
//!
//! It signs only an SSH login: data that is a user authentication request
//! for the `publickey` method with this very key ([`login_request`]). The
//! device key is also this device's QUIC client key and signs its pairing
//! proofs, so a signature over anything else could stand in for this
//! device somewhere else. Anything that is not a login is refused.
//!
//! It listens on a Unix socket in the user's runtime directory, or on a
//! named pipe on Windows whose access list holds this account alone. Each
//! end checks the other before it trusts it: the agent answers only its
//! own account (the kernel's word for who connected), and a client takes
//! for the agent only what that account made, so another account cannot
//! get a signature or stand in for the agent.

use crate::key::{DeviceKey, Reader, put_string};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const FAILURE: u8 = 5;
const REQUEST_IDENTITIES: u8 = 11;
const IDENTITIES_ANSWER: u8 = 12;
const SIGN_REQUEST: u8 = 13;
const SIGN_RESPONSE: u8 = 14;

/// Longest request accepted. Sign requests carry a session hash and a few
/// names; 256 KiB is OpenSSH's own limit.
const MAX_REQUEST: usize = 256 * 1024;

/// SSH_MSG_USERAUTH_REQUEST (RFC 4252).
const USERAUTH_REQUEST: u8 = 50;

/// Why the agent would not sign some data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotALogin {
    /// Not an SSH user authentication request for the `publickey` method.
    NotUserauth,
    /// A login request, for some other key.
    OtherKey,
}

impl std::fmt::Display for NotALogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotUserauth => {
                "refused to sign: the data isn't an SSH login request. This agent signs only \
                 `publickey` logins with the device key, never other data (an SSHSIG file \
                 signature, a Git commit, arbitrary bytes)"
            }
            Self::OtherKey => "refused to sign: the login request names another key",
        })
    }
}

impl std::error::Error for NotALogin {}

/// Checks that `data` is what an SSH client signs to log in with `key`
/// (RFC 4252 section 7): a session identifier, then
/// `SSH_MSG_USERAUTH_REQUEST` for the `ssh-connection` service with the
/// `publickey` method (or OpenSSH's `publickey-hostbound-v00@openssh.com`,
/// which adds the server's host key), a signature flag of true, and this
/// key's algorithm and blob, with nothing after. OpenSSH's own ssh-agent
/// makes the same check for keys restricted to logins.
pub fn login_request(key: &DeviceKey, data: &[u8]) -> Result<(), NotALogin> {
    let mut r = Reader(data);
    let parsed = (|| {
        let session = r.string()?;
        // A session identifier is a key-exchange hash: 20 to 64 bytes.
        if !(1..=64).contains(&session.len()) || r.byte()? != USERAUTH_REQUEST {
            return None;
        }
        let _user = r.string()?;
        if r.string()? != b"ssh-connection" {
            return None;
        }
        let hostbound = match r.string()? {
            b"publickey" => false,
            b"publickey-hostbound-v00@openssh.com" => true,
            _ => return None,
        };
        if r.byte()? != 1 {
            return None;
        }
        let algorithm = r.string()?;
        let blob = r.string()?;
        if hostbound {
            r.string()?;
        }
        r.0.is_empty().then_some((algorithm, blob))
    })();
    let (algorithm, blob) = parsed.ok_or(NotALogin::NotUserauth)?;
    if algorithm != crate::key::KEY_TYPE.as_bytes() || blob != key.public_blob().as_slice() {
        return Err(NotALogin::OtherKey);
    }
    Ok(())
}

/// The answer to one request, without its length prefix.
pub fn answer(key: &DeviceKey, comment: &str, request: &[u8]) -> Vec<u8> {
    answer_why(key, comment, request).0
}

/// The answer to one request, and why a sign request was refused.
fn answer_why(key: &DeviceKey, comment: &str, request: &[u8]) -> (Vec<u8>, Option<NotALogin>) {
    let Some((&kind, body)) = request.split_first() else {
        return (vec![FAILURE], None);
    };
    match kind {
        REQUEST_IDENTITIES => {
            let mut out = vec![IDENTITIES_ANSWER];
            out.extend_from_slice(&1u32.to_be_bytes());
            put_string(&mut out, &key.public_blob());
            put_string(&mut out, comment.as_bytes());
            (out, None)
        }
        SIGN_REQUEST => {
            let mut r = Reader(body);
            let (Some(blob), Some(data)) = (r.string(), r.string()) else {
                return (vec![FAILURE], None);
            };
            // The flags only choose RSA hashes; a P-256 key has one.
            if blob != key.public_blob().as_slice() {
                return (vec![FAILURE], None);
            }
            if let Err(why) = login_request(key, data) {
                return (vec![FAILURE], Some(why));
            }
            match key.sign(data) {
                Ok(signature) => {
                    let mut out = vec![SIGN_RESPONSE];
                    put_string(&mut out, &signature);
                    (out, None)
                }
                Err(_) => (vec![FAILURE], None),
            }
        }
        _ => (vec![FAILURE], None),
    }
}

/// Answers requests on one connection until the client hangs up.
///
/// `admit` is asked once, after the first request is read and before
/// anything is answered: a Windows pipe names its client only then.
async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    key: &DeviceKey,
    comment: &str,
    last_used: &AtomicU64,
    started: Instant,
    admit: impl FnOnce(&S) -> bool,
) -> io::Result<()> {
    let mut admit = Some(admit);
    loop {
        let mut len = [0u8; 4];
        match stream.read_exact(&mut len).await {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        }
        let len = u32::from_be_bytes(len) as usize;
        if len > MAX_REQUEST {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request too long",
            ));
        }
        let mut request = vec![0u8; len];
        stream.read_exact(&mut request).await?;
        if admit.take().is_some_and(|admit| !admit(&stream)) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refused a caller that isn't this account",
            ));
        }
        last_used.store(started.elapsed().as_secs(), Ordering::Relaxed);
        let (reply, refused) = answer_why(key, comment, &request);
        // The protocol's failure carries no reason, and ssh says only
        // "agent refused operation": say why where `pace ssh-agent` runs
        // in the foreground.
        if let Some(why) = refused {
            eprintln!("{why}");
        }
        stream
            .write_all(&(reply.len() as u32).to_be_bytes())
            .await?;
        stream.write_all(&reply).await?;
    }
}

/// Where the agent for the fleet directory `scope` listens. One agent per
/// fleet directory, so two data directories on one machine (as in tests)
/// never share one.
///
/// Every spelling of the directory names the same agent: the absolute
/// path is what is hashed. The processes that meet here are given the
/// directory differently (`pace ssh` as typed, `pace ssh-proxy` from the
/// ssh_config with forward slashes on Windows, the agent it starts as an
/// absolute path), and a name taken from each spelling as written left the
/// proxy waiting at a pipe no agent served.
pub fn socket_path(scope: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    let scope = std::path::absolute(scope).unwrap_or_else(|_| scope.to_path_buf());
    let tag = hex::encode(&Sha256::digest(scope.to_string_lossy().as_bytes())[..6]);
    #[cfg(windows)]
    {
        PathBuf::from(format!(r"\\.\pipe\pace-remote-agent-{tag}"))
    }
    #[cfg(not(windows))]
    {
        // The runtime directory (Linux) is private to the user and cleared
        // at logout. Elsewhere, the fleet directory's parent: a socket path
        // must stay under about 100 bytes.
        match dirs::runtime_dir() {
            Some(dir) => dir.join(format!("pace-remote-agent-{tag}.sock")),
            None => scope
                .parent()
                .unwrap_or(&scope)
                .join("ssh")
                .join(format!("agent-{tag}.sock")),
        }
    }
}

/// Whether the kernel says this socket's other end is this account.
#[cfg(unix)]
fn is_own_account(stream: &tokio::net::UnixStream) -> bool {
    // SAFETY: getuid has no arguments and cannot fail.
    let own = unsafe { libc::getuid() };
    stream.peer_cred().is_ok_and(|peer| peer.uid() == own)
}

/// Whether this account's agent answers at `path`. Something another
/// account made there is not an agent to hand a login to.
pub async fn is_running(path: &Path) -> bool {
    #[cfg(unix)]
    {
        tokio::net::UnixStream::connect(path)
            .await
            .is_ok_and(|stream| is_own_account(&stream))
    }
    #[cfg(windows)]
    {
        crate::own_pipe::is_own(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// How long a socket nobody answers at is left alone before it is taken
/// for a dead helper's: a helper that is starting has made its socket and
/// answers a moment later.
#[cfg(unix)]
const STALE_AFTER: Duration = Duration::from_secs(10);

/// The other helpers' sockets beside `own` (same name but for the tag:
/// `pace-remote-agent-<tag>.sock`), for a sweep of the ones left behind.
#[cfg(unix)]
fn sibling_sockets(own: &Path) -> Vec<PathBuf> {
    const TAIL: usize = 12 + ".sock".len();
    let (Some(dir), Some(name)) = (own.parent(), own.file_name().and_then(|n| n.to_str())) else {
        return Vec::new();
    };
    let is_ours = |name: &str, prefix: &str| {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(".sock"))
            .is_some_and(|tag| tag.len() == 12 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    // Only where this helper's own name has that shape: a path given by
    // hand names no family of sockets.
    let Some(prefix) = name.len().checked_sub(TAIL).and_then(|at| name.get(..at)) else {
        return Vec::new();
    };
    if prefix.is_empty() || !is_ours(name, prefix) {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n != name && is_ours(n, prefix))
        })
        .map(|e| e.path())
        .collect()
}

/// Removes the sockets that helpers which were killed left in this one's
/// directory. A helper that ends by itself removes its own; one that is
/// killed outright cannot, and each data directory has a socket of its
/// own, so they would pile up until the next sign-out. One is removed only
/// when it is a socket, older than [`STALE_AFTER`], and the system says
/// nobody listens on it (the connection is refused): never one a live
/// helper serves.
#[cfg(unix)]
async fn sweep_stale(own: &Path) {
    use std::os::unix::fs::FileTypeExt;
    for path in sibling_sockets(own) {
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= STALE_AFTER);
        if !meta.file_type().is_socket() || !old {
            continue;
        }
        match tokio::net::UnixStream::connect(&path).await {
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                let _ = std::fs::remove_file(&path);
            }
            _ => {}
        }
    }
}

/// Removes this helper's socket as it ends, unless the file at `path` is
/// no longer the one it made (`made`: its device and inode): another
/// helper that started at the same moment may be serving there now.
#[cfg(unix)]
fn remove_own(path: &Path, made: Option<(u64, u64)>) {
    use std::os::unix::fs::MetadataExt;
    let now = std::fs::symlink_metadata(path)
        .ok()
        .map(|m| (m.dev(), m.ino()));
    if now.is_some() && now == made {
        let _ = std::fs::remove_file(path);
    }
}

/// Serves the agent at `path` until it has been idle for `idle` (or
/// forever when `None`), or until it is asked to stop (SIGTERM, SIGINT or
/// SIGHUP on Unix), and removes its socket either way.
pub async fn serve(
    path: &Path,
    key: DeviceKey,
    comment: String,
    idle: Option<Duration>,
) -> io::Result<()> {
    let key = Arc::new(key);
    let comment = Arc::new(comment);
    let started = Instant::now();
    let last_used = Arc::new(AtomicU64::new(0));
    let idle_left = {
        let last_used = last_used.clone();
        move || {
            idle.map(|idle| {
                let used = Duration::from_secs(last_used.load(Ordering::Relaxed));
                (started + used + idle).saturating_duration_since(Instant::now())
            })
        }
    };
    let idle_left = &idle_left;
    let expired = || async move {
        loop {
            match idle_left() {
                None => std::future::pending::<()>().await,
                Some(left) if left.is_zero() => return,
                Some(left) => tokio::time::sleep(left).await,
            }
        }
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        use tokio::signal::unix::{SignalKind, signal};
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        if is_running(path).await {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("an agent is already running at {}", path.display()),
            ));
        }
        // Nobody answers there: what is left is a dead helper's.
        let _ = std::fs::remove_file(path);
        sweep_stale(path).await;
        // Asked to stop, it ends as it does when idle, so its socket goes
        // with it. Listened for before the socket exists, so no signal
        // can end it between the two.
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut hangup = signal(SignalKind::hangup())?;
        let listener = tokio::net::UnixListener::bind(path)?;
        let made = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.dev(), m.ino()));
        if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            remove_own(path, made);
            return Err(e);
        }
        let result = loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (stream, _) = match accepted {
                        Ok(a) => a,
                        Err(e) => break Err(e),
                    };
                    // Hung up on before a byte is read.
                    if !is_own_account(&stream) {
                        eprintln!("refused a caller of the ssh-agent: not this account");
                        continue;
                    }
                    let (key, comment, last_used) = (key.clone(), comment.clone(), last_used.clone());
                    tokio::spawn(async move {
                        let _ = serve_connection(stream, &key, &comment, &last_used, started, |_| true).await;
                    });
                }
                _ = expired() => break Ok(()),
                _ = terminate.recv() => break Ok(()),
                _ = interrupt.recv() => break Ok(()),
                _ = hangup.recv() => break Ok(()),
            }
        };
        drop(listener);
        remove_own(path, made);
        result
    }
    #[cfg(windows)]
    {
        let own = pace_network::current_user_sid()?;
        // The first of its name: a pipe someone else made there is not
        // joined.
        let mut server = crate::own_pipe::instance(path, &own, true).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "can't make the pipe {}: {e}. If another account's program holds that name, \
                     end it and try again",
                    path.display()
                ),
            )
        })?;
        loop {
            tokio::select! {
                connected = server.connect() => {
                    connected?;
                    let next = crate::own_pipe::instance(path, &own, false)?;
                    let stream = std::mem::replace(&mut server, next);
                    let (key, comment, last_used) = (key.clone(), comment.clone(), last_used.clone());
                    let own = own.clone();
                    tokio::spawn(async move {
                        let admit = |pipe: &_| crate::own_pipe::client_is(pipe, &own);
                        let _ = serve_connection(stream, &key, &comment, &last_used, started, admit).await;
                    });
                }
                _ = expired() => return Ok(()),
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, key, comment, expired);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the fleet's ssh-agent runs on Unix and Windows only",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::Identity;

    fn device() -> DeviceKey {
        DeviceKey::of(&Identity::generate().unwrap())
    }

    /// What an SSH client signs to log in (RFC 4252 section 7).
    fn login(key: &DeviceKey, method: &str, service: &str, flag: u8) -> Vec<u8> {
        let mut data = Vec::new();
        put_string(&mut data, &[7; 32]);
        data.push(USERAUTH_REQUEST);
        put_string(&mut data, b"you");
        put_string(&mut data, service.as_bytes());
        put_string(&mut data, method.as_bytes());
        data.push(flag);
        put_string(&mut data, crate::key::KEY_TYPE.as_bytes());
        put_string(&mut data, &key.public_blob());
        if method.starts_with("publickey-hostbound") {
            put_string(&mut data, b"the server's host key blob");
        }
        data
    }

    fn sign(key: &DeviceKey, data: &[u8]) -> Vec<u8> {
        let mut request = vec![SIGN_REQUEST];
        put_string(&mut request, &key.public_blob());
        put_string(&mut request, data);
        request.extend_from_slice(&0u32.to_be_bytes());
        answer(key, "test", &request)
    }

    #[test]
    fn signs_only_a_login_with_its_own_key() {
        let key = device();
        let other = device();
        // A login, either form: signed.
        for method in ["publickey", "publickey-hostbound-v00@openssh.com"] {
            let data = login(&key, method, "ssh-connection", 1);
            assert_eq!(login_request(&key, &data), Ok(()));
            assert_eq!(sign(&key, &data)[0], SIGN_RESPONSE);
        }
        let refused = |data: &[u8]| {
            assert_eq!(sign(&key, data), vec![FAILURE]);
            login_request(&key, data).unwrap_err()
        };
        // Anything else: refused. The pairing proof's message, an SSHSIG
        // blob, empty data.
        assert_eq!(
            refused(b"paceremote pair viewer v1\0 and an exporter value"),
            NotALogin::NotUserauth
        );
        assert_eq!(refused(b"SSHSIG\0\0\0\x03git"), NotALogin::NotUserauth);
        assert_eq!(refused(b""), NotALogin::NotUserauth);
        // A login request with something wrong in it.
        let password = login(&key, "password", "ssh-connection", 1);
        assert_eq!(refused(&password), NotALogin::NotUserauth);
        let other_service = login(&key, "publickey", "ssh-userauth", 1);
        assert_eq!(refused(&other_service), NotALogin::NotUserauth);
        let query = login(&key, "publickey", "ssh-connection", 0);
        assert_eq!(refused(&query), NotALogin::NotUserauth);
        let mut trailing = login(&key, "publickey", "ssh-connection", 1);
        trailing.push(0);
        assert_eq!(refused(&trailing), NotALogin::NotUserauth);
        // A login for another key.
        let theirs = login(&other, "publickey", "ssh-connection", 1);
        assert_eq!(refused(&theirs), NotALogin::OtherKey);
    }
}
