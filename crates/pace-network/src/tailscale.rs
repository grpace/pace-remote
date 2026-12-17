//! The machine's own Tailscale, when it has one: this device's tailnet
//! addresses and the identity of whoever is connecting, asked of the local
//! Tailscale daemon. Nothing here starts, configures or signs in to
//! Tailscale; it only reads.
//!
//! The node built into Pace Remote (`crate::node`) answers the same
//! questions the same way, so one [`LocalApi`] asks either, and `WhoIs` is
//! the same check through both. [`here`] is the one in use on this machine.

use serde::Deserialize;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Where the daemon listens: a Unix socket on Linux (and for the
/// open-source daemon on macOS), a named pipe on Windows. The Tailscale
/// app on macOS listens on loopback TCP instead: see `macos`.
#[cfg(all(unix, not(target_os = "macos")))]
const SYSTEM_SOCKET: &str = "/var/run/tailscale/tailscaled.sock";
#[cfg(target_os = "macos")]
const SYSTEM_SOCKET: &str = "/var/run/tailscaled.socket";
#[cfg(windows)]
const SYSTEM_SOCKET: &str = r"\\.\pipe\ProtectedPrefix\Administrators\Tailscale\tailscaled";
const TIMEOUT: Duration = Duration::from_secs(3);

/// What went wrong asking Tailscale.
#[derive(Debug, thiserror::Error)]
pub enum TailscaleError {
    #[error("can't reach the Tailscale daemon at {path}: {source}")]
    Unreachable {
        path: String,
        source: std::io::Error,
    },
    #[error("the Tailscale daemon didn't answer in time")]
    TimedOut,
    #[error("unexpected answer from the Tailscale daemon: {0}")]
    BadAnswer(String),
}

/// A device on the tailnet, as Tailscale identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetNode {
    /// DNS name without the trailing dot, such as `desk.tail1234.ts.net`.
    pub name: String,
    /// Tailscale's stable node ID: survives renames and address changes.
    pub stable_id: String,
    pub user_id: u64,
    /// The owner's sign-in name, when the daemon reported it.
    pub login: Option<String>,
    pub addresses: Vec<IpAddr>,
    /// ACL tags. A tagged device belongs to the tailnet, not to a person.
    pub tags: Vec<String>,
    /// When the device's Tailscale key expires, as Unix seconds. `None`
    /// when key expiry is turned off, which is what a host needs: a host
    /// whose key expires drops off the tailnet until someone signs it in
    /// again in person.
    pub key_expires: Option<u64>,
    /// Whether Tailscale sees the device right now, when it says.
    pub online: Option<bool>,
    /// Its operating system as Tailscale names it (`linux`, `windows`,
    /// `macOS`, `iOS`, `android`), when it says.
    pub os: Option<String>,
}

/// How Tailscale currently reaches a peer: direct UDP or through a DERP relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeerPath {
    Direct,
    /// Relayed through the named DERP region (e.g. `"ord"`), or empty if unnamed.
    Relay(String),
}

/// What Tailscale says of this device and its tailnet.
#[derive(Debug, Clone)]
pub struct TailnetStatus {
    /// Whether Tailscale is signed in and connected.
    pub running: bool,
    /// The daemon's own word for its state, such as `NeedsLogin`.
    pub state: String,
    pub me: TailnetNode,
    /// The page where a person signs this device in, while it waits for
    /// that.
    pub auth_url: Option<String>,
    /// What the daemon says is wrong, in its own words: why it isn't
    /// connected, when it isn't.
    pub health: Vec<String>,
}

/// The local Tailscale daemon's API.
#[derive(Debug, Clone)]
pub struct LocalApi {
    socket: PathBuf,
    /// A loopback port and the token that proves the caller may ask, in
    /// place of `socket`: the Tailscale app on macOS, and the node built
    /// into Pace Remote on every system.
    tcp: Option<Loopback>,
}

/// A local API served on a loopback port.
#[derive(Debug, Clone)]
struct Loopback {
    port: u16,
    token: String,
    /// The built-in node's server also wants a header that a web page
    /// cannot send.
    built_in: bool,
}

#[cfg(target_os = "macos")]
mod macos {
    //! The Tailscale app for macOS (the standalone build and the App
    //! Store one) runs its daemon inside a system or network extension,
    //! which serves the local API on a loopback TCP port instead of a Unix
    //! socket. A request must carry a token, as the password of HTTP basic
    //! authentication, that the app writes to a file only local
    //! administrators (the standalone build) or the signed-in user (the
    //! App Store build) can read. This is what Tailscale's own command line
    //! does on macOS; no elevated rights are needed.
    use std::{fs, path::Path};

    /// The standalone build: `/Library/Tailscale/ipnport` is a symbolic
    /// link whose target is the port, and `sameuserproof-<port>` beside it
    /// holds the token.
    fn standalone() -> Option<(u16, String)> {
        let dir = Path::new("/Library/Tailscale");
        let port: u16 = fs::read_link(dir.join("ipnport"))
            .ok()?
            .to_str()?
            .parse()
            .ok()?;
        let token = fs::read_to_string(dir.join(format!("sameuserproof-{port}"))).ok()?;
        let token = token.trim();
        (!token.is_empty()).then(|| (port, token.to_owned()))
    }

    /// The App Store build: a file named `sameuserproof-<port>-<token>` in
    /// the app's group container in the user's Library.
    fn app_store() -> Option<(u16, String)> {
        let containers = dirs_home()?.join("Library/Group Containers");
        for container in fs::read_dir(containers).ok()?.flatten() {
            if !container
                .file_name()
                .to_string_lossy()
                .ends_with("io.tailscale.ipn.macos")
            {
                continue;
            }
            for entry in fs::read_dir(container.path()).ok()?.flatten() {
                let name = entry.file_name();
                let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("sameuserproof-"))
                else {
                    continue;
                };
                if let Some((port, token)) = rest.split_once('-')
                    && let Ok(port) = port.parse()
                    && !token.is_empty()
                {
                    return Some((port, token.to_owned()));
                }
            }
        }
        None
    }

    fn dirs_home() -> Option<std::path::PathBuf> {
        std::env::var_os("HOME").map(Into::into)
    }

    /// The app's port and token, if the app is installed and running.
    pub fn find() -> Option<(u16, String)> {
        standalone().or_else(app_store)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawStatus {
    #[serde(default)]
    backend_state: String,
    #[serde(rename = "AuthURL", default)]
    auth_url: String,
    #[serde(default, deserialize_with = "null_is_empty")]
    health: Vec<String>,
    #[serde(rename = "Self")]
    me: Option<RawStatusNode>,
    #[serde(default, deserialize_with = "null_is_empty")]
    user: HashMap<String, RawUser>,
    /// Keyed by node key; absent when peers were not asked for.
    #[serde(default)]
    peer: Option<HashMap<String, RawStatusNode>>,
}

#[derive(Deserialize)]
struct RawStatusNode {
    #[serde(rename = "ID", default)]
    id: String,
    #[serde(rename = "UserID", default)]
    user_id: u64,
    #[serde(rename = "DNSName", default)]
    dns_name: String,
    #[serde(rename = "TailscaleIPs", default, deserialize_with = "null_is_empty")]
    ips: Vec<IpAddr>,
    #[serde(rename = "Tags", default, deserialize_with = "null_is_empty")]
    tags: Vec<String>,
    #[serde(rename = "KeyExpiry", default)]
    key_expiry: Option<String>,
    #[serde(rename = "Online", default)]
    online: Option<bool>,
    #[serde(rename = "OS", default)]
    os: Option<String>,
    #[serde(rename = "CurAddr", default)]
    cur_addr: String,
    #[serde(rename = "Relay", default)]
    relay: String,
}

/// A list or map the daemon writes as `null` while it starts (seen on
/// Windows just after a restart: `"User": null`), read as empty rather
/// than as a daemon that is not running.
fn null_is_empty<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawUser {
    #[serde(default)]
    login_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawWhoIs {
    node: RawWhoIsNode,
    user_profile: Option<RawUser>,
}

#[derive(Deserialize)]
struct RawWhoIsNode {
    #[serde(rename = "StableID", default)]
    stable_id: String,
    #[serde(rename = "Name", default)]
    name: String,
    #[serde(rename = "User", default)]
    user: u64,
    #[serde(rename = "Addresses", default, deserialize_with = "null_is_empty")]
    addresses: Vec<String>,
    #[serde(rename = "Tags", default, deserialize_with = "null_is_empty")]
    tags: Vec<String>,
}

impl RawStatusNode {
    fn into_node(self, users: &HashMap<String, RawUser>) -> TailnetNode {
        let login = users
            .get(&self.user_id.to_string())
            .map(|u| u.login_name.clone())
            .filter(|l| !l.is_empty());
        TailnetNode {
            name: trim_name(&self.dns_name),
            stable_id: self.id,
            user_id: self.user_id,
            login,
            addresses: self.ips,
            tags: self.tags,
            key_expires: self.key_expiry.as_deref().and_then(parse_rfc3339_utc),
            online: self.online,
            os: self.os.filter(|o| !o.is_empty()),
        }
    }
}

/// Seconds since the Unix epoch for a timestamp like `2027-05-12T01:45:31Z`.
/// Fractions of a second are ignored; anything but UTC is refused.
fn parse_rfc3339_utc(text: &str) -> Option<u64> {
    let text = text.strip_suffix('Z')?;
    let (date, time) = text.split_once('T')?;
    let mut date = date.split('-').map(str::parse::<i64>);
    let (y, m, d) = (date.next()?.ok()?, date.next()?.ok()?, date.next()?.ok()?);
    let time = time.split('.').next()?;
    let mut time = time.split(':').map(str::parse::<i64>);
    let (hh, mm, ss) = (time.next()?.ok()?, time.next()?.ok()?, time.next()?.ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || y < 1970 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

fn trim_name(name: &str) -> String {
    name.trim_end_matches('.').to_owned()
}

impl LocalApi {
    /// The system's Tailscale daemon, if it looks installed. Whether it
    /// answers is only known by asking it.
    pub fn system() -> Option<Self> {
        #[cfg(target_os = "macos")]
        if let Some((port, token)) = macos::find() {
            return Some(Self {
                socket: PathBuf::new(),
                tcp: Some(Loopback {
                    port,
                    token,
                    built_in: false,
                }),
            });
        }
        // A named pipe cannot be probed without connecting to it, so on
        // Windows the first request finds out.
        (cfg!(windows) || Path::new(SYSTEM_SOCKET).exists()).then(|| Self::at(SYSTEM_SOCKET))
    }

    /// The local API at the socket `socket`.
    pub fn at(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
            tcp: None,
        }
    }

    /// The node built into Pace Remote, which serves the same API on a
    /// loopback port (`crate::node`).
    pub(crate) fn built_in(port: u16, token: String) -> Self {
        Self {
            socket: PathBuf::new(),
            tcp: Some(Loopback {
                port,
                token,
                built_in: true,
            }),
        }
    }

    /// Whether this is the node built into Pace Remote, not the Tailscale
    /// app.
    pub fn is_built_in(&self) -> bool {
        self.tcp.as_ref().is_some_and(|tcp| tcp.built_in)
    }

    /// Where the daemon is reached, for messages.
    fn place(&self) -> String {
        if let Some(tcp) = &self.tcp {
            return format!("127.0.0.1:{}", tcp.port);
        }
        self.socket.display().to_string()
    }

    /// One GET. Returns the status code and body.
    async fn get(&self, path: &str) -> Result<(u16, Vec<u8>), TailscaleError> {
        // HTTP/1.0, so the daemon closes the connection after the body and
        // never chunks it.
        let mut auth = String::new();
        if let Some(tcp) = &self.tcp {
            use base64::{Engine, engine::general_purpose::STANDARD};
            auth = format!(
                "Authorization: Basic {}\r\n{}",
                STANDARD.encode(format!(":{}", tcp.token)),
                if tcp.built_in {
                    "Sec-Tailscale: localapi\r\n"
                } else {
                    ""
                }
            );
        }
        let request = format!("GET {path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\n{auth}\r\n");
        async fn exchange(
            mut stream: impl AsyncRead + AsyncWrite + Unpin,
            request: &str,
        ) -> std::io::Result<Vec<u8>> {
            stream.write_all(request.as_bytes()).await?;
            let mut response = Vec::new();
            stream.read_to_end(&mut response).await?;
            Ok(response)
        }
        let exchange = async {
            if let Some(tcp) = &self.tcp {
                let stream = tokio::net::TcpStream::connect(("127.0.0.1", tcp.port)).await?;
                return exchange(stream, &request).await;
            }
            #[cfg(unix)]
            let stream = tokio::net::UnixStream::connect(&self.socket).await?;
            // Every instance of tailscaled's pipe can be in use for a
            // moment (the app, the host's caller checks and Tailscale's own
            // tray ask at once): that is "wait", not "not running". Tried
            // again until the timeout around this ends it.
            #[cfg(windows)]
            let stream = loop {
                const ERROR_PIPE_BUSY: i32 = 231;
                match tokio::net::windows::named_pipe::ClientOptions::new().open(&self.socket) {
                    Ok(stream) => break stream,
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Err(e) => return Err(e),
                }
            };
            exchange(stream, &request).await
        };
        let response = tokio::time::timeout(TIMEOUT, exchange)
            .await
            .map_err(|_| TailscaleError::TimedOut)?
            .map_err(|source| TailscaleError::Unreachable {
                path: self.place(),
                source,
            })?;
        let split = response
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| TailscaleError::BadAnswer("no HTTP header".into()))?;
        let head = String::from_utf8_lossy(&response[..split]);
        let code = head
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| TailscaleError::BadAnswer("no HTTP status".into()))?;
        Ok((code, response[split + 4..].to_vec()))
    }

    async fn raw_status(&self, peers: bool) -> Result<RawStatus, TailscaleError> {
        let (code, body) = self
            .get(&format!("/localapi/v0/status?peers={peers}"))
            .await?;
        if code != 200 {
            return Err(TailscaleError::BadAnswer(format!("status returned {code}")));
        }
        serde_json::from_slice(&body).map_err(|e| TailscaleError::BadAnswer(e.to_string()))
    }

    /// This device's place on the tailnet.
    pub async fn status(&self) -> Result<TailnetStatus, TailscaleError> {
        let raw = self.raw_status(false).await?;
        let me = raw
            .me
            .ok_or_else(|| TailscaleError::BadAnswer("status has no Self".into()))?;
        Ok(TailnetStatus {
            running: raw.backend_state == "Running",
            state: raw.backend_state,
            me: me.into_node(&raw.user),
            auth_url: Some(raw.auth_url).filter(|url| !url.is_empty()),
            health: raw.health,
        })
    }

    /// Whether Tailscale installs its own updates on this machine. `None`
    /// when the daemon does not say. A host is reached through Tailscale,
    /// so its security fixes need to arrive without someone visiting.
    pub async fn auto_updates(&self) -> Result<Option<bool>, TailscaleError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Prefs {
            auto_update: Option<AutoUpdate>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct AutoUpdate {
            apply: Option<bool>,
        }
        let (code, body) = self.get("/localapi/v0/prefs").await?;
        if code != 200 {
            return Ok(None);
        }
        let prefs: Prefs =
            serde_json::from_slice(&body).map_err(|e| TailscaleError::BadAnswer(e.to_string()))?;
        Ok(prefs.auto_update.and_then(|a| a.apply))
    }

    /// Whether Tailscale stays connected with nobody signed in (Windows'
    /// Run Unattended; other systems run it as a service anyway). `None`
    /// when it did not say.
    pub async fn unattended(&self) -> Result<Option<bool>, TailscaleError> {
        // The built-in node runs as long as what holds it does: it has no
        // setting for this, and needs none.
        if self.is_built_in() {
            return Ok(None);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Prefs {
            force_daemon: Option<bool>,
        }
        let (code, body) = self.get("/localapi/v0/prefs").await?;
        if code != 200 {
            return Ok(None);
        }
        let prefs: Prefs =
            serde_json::from_slice(&body).map_err(|e| TailscaleError::BadAnswer(e.to_string()))?;
        Ok(prefs.force_daemon)
    }

    /// Every device on the tailnet this one can see, itself first.
    pub async fn devices(&self) -> Result<Vec<TailnetNode>, TailscaleError> {
        let raw = self.raw_status(true).await?;
        let mut peers: Vec<TailnetNode> = raw
            .peer
            .unwrap_or_default()
            .into_values()
            .map(|node| node.into_node(&raw.user))
            .collect();
        peers.sort_by(|a, b| a.name.cmp(&b.name));
        let mut devices: Vec<TailnetNode> = raw
            .me
            .map(|node| node.into_node(&raw.user))
            .into_iter()
            .collect();
        devices.append(&mut peers);
        Ok(devices)
    }

    /// Whether Tailscale currently reaches the peer owning `ip` directly over
    /// UDP (`PeerPath::Direct`) or via a DERP relay (`PeerPath::Relay`).
    /// Returns `None` if Tailscale is unreachable or the peer has no path yet.
    pub async fn peer_path(&self, ip: IpAddr) -> Option<PeerPath> {
        let raw = self.raw_status(true).await.ok()?;
        let peer = raw.peer?.into_values().find(|p| p.ips.contains(&ip))?;
        if !peer.cur_addr.trim().is_empty() {
            Some(PeerPath::Direct)
        } else if !peer.relay.trim().is_empty() {
            Some(PeerPath::Relay(peer.relay.trim().to_owned()))
        } else {
            None
        }
    }

    /// The tailnet address of the device called `name`: its full DNS name
    /// or just the first label, in any case. `Ok(None)` when no device has
    /// that name, so the caller can fall back to ordinary DNS.
    ///
    /// Asking Tailscale instead of the system resolver matters: a short
    /// name can also be a name on the local network, and a session must go
    /// to the tailnet device.
    pub async fn resolve(&self, name: &str) -> Result<Option<IpAddr>, TailscaleError> {
        let wanted = name.trim_end_matches('.').to_ascii_lowercase();
        Ok(self.devices().await?.into_iter().find_map(|device| {
            let full = device.name.to_ascii_lowercase();
            let short = full.split('.').next().unwrap_or("");
            (full == wanted || short == wanted)
                .then(|| {
                    // IPv4 first: every tailnet device has one.
                    device
                        .addresses
                        .iter()
                        .find(|a| a.is_ipv4())
                        .or(device.addresses.first())
                        .copied()
                })
                .flatten()
        }))
    }

    /// Who owns the tailnet address a connection came from. `Ok(None)`
    /// when the address is not a device on this tailnet at all.
    pub async fn whois(&self, addr: SocketAddr) -> Result<Option<TailnetNode>, TailscaleError> {
        let (code, body) = self.get(&format!("/localapi/v0/whois?addr={addr}")).await?;
        match code {
            200 => {}
            404 => return Ok(None),
            other => return Err(TailscaleError::BadAnswer(format!("whois returned {other}"))),
        }
        let raw: RawWhoIs =
            serde_json::from_slice(&body).map_err(|e| TailscaleError::BadAnswer(e.to_string()))?;
        Ok(Some(TailnetNode {
            name: trim_name(&raw.node.name),
            stable_id: raw.node.stable_id,
            user_id: raw.node.user,
            login: raw
                .user_profile
                .map(|u| u.login_name)
                .filter(|l| !l.is_empty()),
            addresses: raw
                .node
                .addresses
                .iter()
                .filter_map(|a| a.split('/').next()?.parse().ok())
                .collect(),
            tags: raw.node.tags,
            // WhoIs is about who is calling, not about their key's lifetime.
            key_expires: None,
            online: None,
            os: None,
        }))
    }
}

/// This machine's Tailscale, to ask: the Tailscale app's daemon, or the
/// node built into Pace Remote where that is the one in use
/// (`crate::tailnet::choose`). `None` when the machine has neither.
pub fn here() -> Option<LocalApi> {
    crate::tailnet::api()
}

/// Why a tailnet device may or may not connect to this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Allowed,
    /// The address is not a device on this tailnet.
    NotOnTailnet,
    /// The device belongs to someone else on the tailnet.
    OtherUser {
        login: Option<String>,
    },
}

/// Decides whether `peer` may reach a host that is `me`.
///
/// A host owned by a person accepts that person's devices. A tagged host
/// belongs to the tailnet, not to a person, so the tailnet's access rules
/// are what limit who reaches it; anything they let through is accepted
/// here. Either way the device's own key is checked separately.
pub fn admit(me: &TailnetNode, peer: Option<&TailnetNode>) -> Admission {
    let Some(peer) = peer else {
        return Admission::NotOnTailnet;
    };
    if !me.tags.is_empty() || same_person(me, peer) {
        Admission::Allowed
    } else {
        Admission::OtherUser {
            login: peer.login.clone(),
        }
    }
}

/// Whether the device at `addr` is this device's own: this machine itself
/// (loopback), or a tailnet device Tailscale says belongs to the same user.
/// An error when Tailscale cannot be asked, which callers treat as no.
pub async fn is_own_device(addr: SocketAddr) -> Result<bool, TailscaleError> {
    if addr.ip().is_loopback() {
        return Ok(true);
    }
    let api = here().ok_or_else(|| TailscaleError::Unreachable {
        path: SYSTEM_SOCKET.to_owned(),
        source: std::io::ErrorKind::NotFound.into(),
    })?;
    let me = api.status().await?.me;
    let peer = api.whois(addr).await?;
    Ok(peer.is_some_and(|p| same_person(&me, &p)))
}

/// Whether two devices are one person's: neither carries a tag, and
/// Tailscale gives both the same user.
///
/// A tagged device belongs to the tailnet, not to a person, and Tailscale
/// files every tagged device of a tailnet under one made-up user
/// (`tagged-devices`), whatever its tag. Two tagged devices therefore
/// share a user ID without sharing an owner, so a tag on either side
/// means no.
pub fn same_person(a: &TailnetNode, b: &TailnetNode) -> bool {
    a.tags.is_empty() && b.tags.is_empty() && same_user(a.user_id, b.user_id)
}

/// Whether two user IDs are the same Tailscale user. On its own this says
/// nothing of tagged devices: `same_person` is the question to ask of two
/// devices.
///
/// A user ID of 0 is one Tailscale did not say: the field is absent while
/// its daemon is still starting, and an absent number reads as 0. Two
/// devices that were both given no user are not thereby the same
/// person's, so 0 never matches, itself included.
fn same_user(a: u64, b: u64) -> bool {
    a != 0 && a == b
}

/// The network interface that carries `ip`, such as `tailscale0`.
///
/// Only Unix has an answer. Windows refuses packets for an address that
/// arrive on another interface by itself (the strong host model), so there
/// is nothing to tie the socket to.
#[cfg(not(unix))]
pub fn interface_for(_ip: IpAddr) -> Option<String> {
    None
}

/// The index of a network interface. It changes when the interface is
/// removed and created again, as Tailscale's is when its daemon restarts.
#[cfg(unix)]
pub fn interface_index(name: &str) -> Option<u32> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: `name` is a valid C string for the length of the call.
    match unsafe { libc::if_nametoindex(name.as_ptr()) } {
        0 => None,
        index => Some(index),
    }
}

/// Sockets are not tied to an interface on this platform.
#[cfg(not(unix))]
pub fn interface_index(_name: &str) -> Option<u32> {
    None
}

/// The network interface that carries `ip`, such as `tailscale0`.
#[cfg(unix)]
pub fn interface_for(ip: IpAddr) -> Option<String> {
    use std::ffi::CStr;
    let mut list = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that is freed
    // below; each entry is read only while the list is alive.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return None;
        }
        let mut found = None;
        let mut cursor = list;
        while !cursor.is_null() {
            let entry = &*cursor;
            cursor = entry.ifa_next;
            if entry.ifa_addr.is_null() {
                continue;
            }
            let address = match (*entry.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let sin = &*(entry.ifa_addr as *const libc::sockaddr_in);
                    IpAddr::from(u32::from_be(sin.sin_addr.s_addr).to_be_bytes())
                }
                libc::AF_INET6 => {
                    let sin6 = &*(entry.ifa_addr as *const libc::sockaddr_in6);
                    IpAddr::from(sin6.sin6_addr.s6_addr)
                }
                _ => continue,
            };
            if address == ip {
                found = Some(
                    CStr::from_ptr(entry.ifa_name)
                        .to_string_lossy()
                        .into_owned(),
                );
                break;
            }
        }
        libc::freeifaddrs(list);
        found
    }
}

// The stand-in daemon listens on a Unix socket.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::net::UnixListener;

    /// A stand-in daemon that answers each request path with canned JSON.
    fn fake_daemon(dir: &Path, answers: Vec<(&'static str, u16, &'static str)>) -> LocalApi {
        let socket = dir.join("tailscaled.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 2048];
                let n = stream.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split_whitespace().nth(1).unwrap_or("");
                let (code, body) = answers
                    .iter()
                    .find(|(prefix, _, _)| path.starts_with(prefix))
                    .map_or((500, "{}"), |(_, code, body)| (*code, *body));
                let response =
                    format!("HTTP/1.0 {code} X\r\nContent-Type: application/json\r\n\r\n{body}");
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        LocalApi::at(socket)
    }

    const STATUS: &str = r#"{"BackendState":"Running","Self":{"ID":"nME","UserID":7,
        "DNSName":"desk.tail1.ts.net.","TailscaleIPs":["100.64.0.1","fd7a::1"]},
        "User":{"7":{"LoginName":"me@example.com"}},
        "Peer":{"nodekey:aa":{"ID":"nPHONE","UserID":7,"DNSName":"Phone.tail1.ts.net.",
        "TailscaleIPs":["fd7a::2","100.64.0.2"],"KeyExpiry":"2027-05-12T01:45:31Z"}}}"#;
    const WHOIS_MINE: &str = r#"{"Node":{"StableID":"nPHONE","Name":"phone.tail1.ts.net.",
        "User":7,"Addresses":["100.64.0.2/32"]},"UserProfile":{"LoginName":"me@example.com"}}"#;
    const WHOIS_OTHER: &str = r#"{"Node":{"StableID":"nX","Name":"x.tail1.ts.net.","User":9,
        "Addresses":["100.64.0.9/32"]},"UserProfile":{"LoginName":"other@example.com"}}"#;

    #[tokio::test]
    async fn reads_status_and_identifies_callers() {
        let dir = tempfile::tempdir().unwrap();
        let api = fake_daemon(
            dir.path(),
            vec![
                ("/localapi/v0/status", 200, STATUS),
                ("/localapi/v0/whois?addr=100.64.0.2", 200, WHOIS_MINE),
                ("/localapi/v0/whois?addr=100.64.0.9", 200, WHOIS_OTHER),
                ("/localapi/v0/whois", 404, "no match"),
            ],
        );
        let status = api.status().await.unwrap();
        assert!(status.running);
        assert_eq!(status.me.name, "desk.tail1.ts.net");
        assert_eq!(status.me.login.as_deref(), Some("me@example.com"));
        assert_eq!(
            status.me.addresses[0],
            "100.64.0.1".parse::<IpAddr>().unwrap()
        );

        let mine = api.whois("100.64.0.2:5000".parse().unwrap()).await.unwrap();
        assert_eq!(mine.as_ref().unwrap().stable_id, "nPHONE");
        assert_eq!(admit(&status.me, mine.as_ref()), Admission::Allowed);

        let other = api.whois("100.64.0.9:5000".parse().unwrap()).await.unwrap();
        assert_eq!(
            admit(&status.me, other.as_ref()),
            Admission::OtherUser {
                login: Some("other@example.com".into())
            }
        );

        // An address from the local network, not the tailnet.
        let stranger = api
            .whois("192.168.1.50:5000".parse().unwrap())
            .await
            .unwrap();
        assert_eq!(
            admit(&status.me, stranger.as_ref()),
            Admission::NotOnTailnet
        );
    }

    #[tokio::test]
    async fn names_resolve_to_tailnet_addresses_only() {
        let dir = tempfile::tempdir().unwrap();
        let api = fake_daemon(dir.path(), vec![("/localapi/v0/status", 200, STATUS)]);
        let v4 = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        // Short or full, any case, and IPv4 preferred whatever the order.
        assert_eq!(api.resolve("phone").await.unwrap(), v4("100.64.0.2"));
        assert_eq!(
            api.resolve("PHONE.tail1.ts.net.").await.unwrap(),
            v4("100.64.0.2")
        );
        assert_eq!(api.resolve("desk").await.unwrap(), v4("100.64.0.1"));
        // Not a tailnet device: the caller decides what to do next.
        assert_eq!(api.resolve("printer").await.unwrap(), None);
        assert_eq!(api.devices().await.unwrap()[0].name, "desk.tail1.ts.net");
    }

    #[test]
    fn only_tailnet_and_loopback_addresses_count_as_yours() {
        let yes = [
            "127.0.0.1",
            "100.64.0.1",
            "100.100.50.5",
            "100.127.255.254",
            "::1",
            "fd7a:115c:a1e0::1",
        ];
        let no = [
            "100.63.255.255",
            "100.128.0.1",
            "10.0.0.2",
            "192.168.1.5",
            "8.8.8.8",
            "fd7a:115c:a1e1::1",
            "2001:db8::1",
        ];
        for ip in yes {
            assert!(is_tailnet_or_loopback(ip.parse().unwrap()), "{ip}");
        }
        for ip in no {
            assert!(!is_tailnet_or_loopback(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test]
    async fn a_tagged_host_leaves_admission_to_the_tailnet_rules() {
        let dir = tempfile::tempdir().unwrap();
        let api = fake_daemon(dir.path(), vec![("/localapi/v0/whois", 200, WHOIS_OTHER)]);
        let host = TailnetNode {
            name: "server.tail1.ts.net".into(),
            stable_id: "nSRV".into(),
            user_id: 1,
            login: None,
            addresses: vec![],
            tags: vec!["tag:pace-host".into()],
            key_expires: None,
            online: None,
            os: None,
        };
        let peer = api.whois("100.64.0.9:1".parse().unwrap()).await.unwrap();
        assert_eq!(admit(&host, peer.as_ref()), Admission::Allowed);
        assert_eq!(admit(&host, None), Admission::NotOnTailnet);
        // A user Tailscale did not name is nobody's: two devices that
        // both came without one are not the same person's.
        let unnamed = TailnetNode {
            user_id: 0,
            tags: Vec::new(),
            ..host.clone()
        };
        let other = TailnetNode {
            user_id: 0,
            ..peer.clone().unwrap()
        };
        assert_ne!(admit(&unnamed, Some(&other)), Admission::Allowed);
        assert!(!same_user(0, 0));
        assert!(same_user(7, 7) && !same_user(7, 8));
        // Tailscale files every tagged device under one user of its
        // own, so two of them share a user ID and not an owner.
        let person = TailnetNode {
            user_id: 7,
            tags: Vec::new(),
            ..host.clone()
        };
        let tagged = TailnetNode {
            user_id: 7,
            ..host.clone()
        };
        assert!(same_person(&person, &person.clone()));
        assert!(!same_person(&tagged, &tagged.clone()));
        assert!(!same_person(&person, &tagged) && !same_person(&tagged, &person));
    }
}

/// Finds a host's address from `host:port` (or `[v6]:port`): an address as
/// it is, a name among the tailnet's devices first, so it cannot land on a
/// machine of the same name on the local network, then ordinary DNS,
/// tailnet addresses and IPv4 first. Viewers call it on every connect and
/// every reconnect, so a host whose address changed is found where it is
/// now. `None` when nothing answers to the name.
pub async fn resolve_host(target: &str) -> std::io::Result<Option<SocketAddr>> {
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Ok(Some(addr));
    }
    let Some((host, port)) = target
        .rsplit_once(':')
        .and_then(|(h, p)| Some((h, p.parse::<u16>().ok()?)))
    else {
        return Ok(None);
    };
    if let Some(api) = here()
        && let Ok(Ok(Some(ip))) =
            tokio::time::timeout(Duration::from_secs(2), api.resolve(host)).await
    {
        return Ok(Some(SocketAddr::new(ip, port)));
    }
    let mut found: Vec<SocketAddr> = tokio::net::lookup_host(target).await?.collect();
    found.sort_by_key(|a| (!is_tailnet_or_loopback(a.ip()), a.is_ipv6()));
    Ok(found.into_iter().next())
}

/// Whether an address can only be reached by you: this machine itself, or
/// a Tailscale address (100.64.0.0/10 and fd7a:115c:a1e0::/48).
pub fn is_tailnet_or_loopback(ip: IpAddr) -> bool {
    ip.is_loopback() || crate::reach::is_tailnet(ip)
}
