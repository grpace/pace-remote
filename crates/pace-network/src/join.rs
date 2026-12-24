//! Joining a fleet: the one way a machine comes in.
//!
//! The new machine (a computer, a laptop, a phone) waits with a **join
//! code**: where it listens and a short secret ([`JoinCode`]). On an admin
//! device the person types the code, or scans it as a QR code that carries
//! the same text. The admin device connects to the address in the code,
//! and the two run SPAKE2 ([`crate::pairing`]) with the secret as the
//! password and both device keys as the identities, then prove the shared
//! key with MACs bound to this TLS connection. So:
//!
//! - the waiting machine learns the caller holds its code, on this very
//!   connection, and takes the roster it is handed (and the root key the
//!   roster names it the holder of) as its fleet's;
//! - the admin device learns the machine answering showed that code, and
//!   signs the keys it proved (its TLS key, and a viewing key it signs for
//!   over the same connection) into the roster.
//!
//! The secret is short, so it is guarded by counting: the waiting machine
//! judges [`pairing::ATTEMPTS`] wrong proofs per code, whoever sends them,
//! then stops; SPAKE2 lets nobody test a guess offline, so each guess costs
//! a connection. Where Tailscale can be asked, each side also checks the
//! other is one of the owner's own devices.
//!
//! What the new machine becomes is the admin device's to decide, within
//! what the machine offers: a machine that shares its screen offers a host
//! key and is added as a computer the fleet can open; one that does not is
//! added as a viewing device, and by default as an admin device, handed
//! the root key over this connection. A machine already in the fleet as a
//! viewing device joins again this way to start sharing its screen.

use crate::{
    Fingerprint, Identity, NetError,
    exchange::{finish, fleet_err, recv, refuse, refuse_join},
    fleet::{Clash, Fleet, FleetDir, FleetError, RootKey, Roster, claimed_root, valid_name},
    pairing::{self, Attempts, Side},
    recv_control, send_control,
};
use pace_protocol::{
    VERSION,
    control::{Control, JoinRefusal, Purpose},
};
use quinn::Connection;
use ring::rand::SecureRandom;
use sha2::{Digest, Sha256};
use std::{
    fmt,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::Mutex,
};

/// UDP port a machine waits on for an admin device by default: not the
/// host's 47600, so a host may run beside it.
pub const DEFAULT_PORT: u16 = 47602;

/// Bits of secret in a code.
const SECRET_BITS: u32 = 23;

/// Bits of the typo check.
const CHECK_BITS: u32 = 5;

/// Crockford's base32: no I, L, O or U, so nothing reads as another.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Why a join code could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CodeError {
    #[error(
        "a join code is 10 or 16 letters and digits, as the device joining shows it (such as \
         7KQ2M-D4XP9)"
    )]
    Length,
    #[error("a join code has only letters and digits, and no U")]
    Letter,
    #[error("this join code has a typo: check it against the one the device joining shows")]
    Typo,
    #[error(
        "{0} isn't an IPv4 address: a device waits to join on its tailnet IPv4 address, or \
         loopback"
    )]
    NotV4(std::net::IpAddr),
}

/// What a machine waiting to join shows: where it listens and a secret.
/// The address is no secret; the secret is never sent.
///
/// Written in Crockford's base32 with a typo check. A tailnet address
/// (100.64.0.0/10) on [`DEFAULT_PORT`] makes 10 characters, `7KQ2M-D4XP9`;
/// any other IPv4 address and port (a stand-in machine on loopback) 16,
/// `0NJ0-...`.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinCode {
    addr: SocketAddrV4,
    secret: u32,
}

impl fmt::Debug for JoinCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinCode")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

fn is_tailnet(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

fn check(bits: u128, len: usize) -> u128 {
    let mut hash = Sha256::new();
    hash.update(b"paceremote join code\0");
    hash.update([len as u8]);
    hash.update(bits.to_be_bytes());
    u128::from(hash.finalize()[0] >> (8 - CHECK_BITS))
}

/// URI prefix for an admin device's pairing QR code (`paceremote://pair/<JoinCode>`).
pub const PAIR_INVITE_PREFIX: &str = "paceremote://pair/";

impl JoinCode {
    /// A new code for a machine listening at `addr`.
    pub fn new(addr: SocketAddr) -> Result<Self, CodeError> {
        let addr = match addr {
            SocketAddr::V4(v4) => v4,
            SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
                Some(ip) => SocketAddrV4::new(ip, v6.port()),
                None => return Err(CodeError::NotV4(addr.ip())),
            },
        };
        let mut b = [0u8; 4];
        ring::rand::SystemRandom::new()
            .fill(&mut b)
            .expect("the system's random source works");
        Ok(Self {
            addr,
            secret: u32::from_le_bytes(b) & ((1 << SECRET_BITS) - 1),
        })
    }

    /// Where the machine waits.
    pub fn addr(&self) -> SocketAddr {
        SocketAddr::V4(self.addr)
    }

    /// The code with the same address and another secret: for tests.
    #[doc(hidden)]
    pub fn with_secret(&self, secret: u32) -> Self {
        Self {
            addr: self.addr,
            secret: secret & ((1 << SECRET_BITS) - 1),
        }
    }

    /// The secret: for tests.
    #[doc(hidden)]
    pub fn secret(&self) -> u32 {
        self.secret
    }

    fn short(&self) -> bool {
        is_tailnet(*self.addr.ip()) && self.addr.port() == DEFAULT_PORT
    }

    /// The payload, without its check, and how many characters it takes.
    fn payload(&self) -> (u128, usize) {
        let secret = u128::from(self.secret);
        if self.short() {
            let low = u128::from(u32::from(*self.addr.ip()) & 0x3f_ffff);
            ((low << SECRET_BITS) | secret, 10)
        } else {
            let ip = u128::from(u32::from(*self.addr.ip()));
            let port = u128::from(self.addr.port());
            // 4 spare bits, zero, after the secret.
            ((((ip << 16) | port) << SECRET_BITS | secret) << 4, 16)
        }
    }

    /// Reads a code as typed or scanned: case, spaces and dashes are
    /// ignored, and I, L and O read as 1, 1 and 0.
    pub fn parse(text: &str) -> Result<Self, CodeError> {
        let mut bits: u128 = 0;
        let mut len = 0;
        for c in text.chars() {
            if c.is_whitespace() || c == '-' {
                continue;
            }
            let c = match c.to_ascii_uppercase() {
                'I' | 'L' => '1',
                'O' => '0',
                c => c,
            };
            let value = ALPHABET
                .iter()
                .position(|a| char::from(*a) == c)
                .ok_or(CodeError::Letter)?;
            len += 1;
            if len > 16 {
                return Err(CodeError::Length);
            }
            bits = (bits << 5) | value as u128;
        }
        if len != 10 && len != 16 {
            return Err(CodeError::Length);
        }
        let payload = bits >> CHECK_BITS;
        if bits & ((1 << CHECK_BITS) - 1) != check(payload, len) {
            return Err(CodeError::Typo);
        }
        let secret_mask = (1u128 << SECRET_BITS) - 1;
        let (addr, secret) = if len == 10 {
            let low = (payload >> SECRET_BITS) as u32;
            let ip = Ipv4Addr::from((100 << 24) | (64 << 16) | low);
            (
                SocketAddrV4::new(ip, DEFAULT_PORT),
                (payload & secret_mask) as u32,
            )
        } else {
            if payload & 0xf != 0 {
                return Err(CodeError::Typo);
            }
            let payload = payload >> 4;
            let port = ((payload >> SECRET_BITS) & 0xffff) as u16;
            let ip = Ipv4Addr::from((payload >> (SECRET_BITS + 16)) as u32);
            (SocketAddrV4::new(ip, port), (payload & secret_mask) as u32)
        };
        Ok(Self { addr, secret })
    }

    /// What both sides prove they hold, as SPAKE2's password.
    fn password(&self) -> Vec<u8> {
        let mut password = b"paceremote join v1\0".to_vec();
        password.extend_from_slice(&self.secret.to_be_bytes());
        password
    }

    /// Domain-separated SPAKE2 password for an admin device's pairing invites
    /// (`Purpose::PairInvite`), so an invite code never cross-talks with a
    /// joiner's `Purpose::Join` code.
    fn invite_password(&self) -> Vec<u8> {
        let mut password = b"paceremote pair invite v1\0".to_vec();
        password.extend_from_slice(&self.secret.to_be_bytes());
        password
    }

    /// Encodes this code as a `paceremote://pair/…` URI for an admin device's QR code.
    pub fn invite_uri(&self) -> String {
        format!("{PAIR_INVITE_PREFIX}{self}")
    }

    /// Parses either a `paceremote://pair/…` URI or a bare pairing code.
    pub fn parse_invite(text: &str) -> Result<Self, CodeError> {
        let trimmed = text.trim();
        let body = if trimmed
            .get(..PAIR_INVITE_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(PAIR_INVITE_PREFIX))
        {
            &trimmed[PAIR_INVITE_PREFIX.len()..]
        } else {
            trimmed
        };
        Self::parse(body)
    }
}

impl fmt::Display for JoinCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (payload, len) = self.payload();
        let bits = (payload << CHECK_BITS) | check(payload, len);
        let group = if len == 10 { 5 } else { 4 };
        for i in 0..len {
            if i > 0 && i % group == 0 {
                f.write_str("-")?;
            }
            let value = (bits >> (5 * (len - 1 - i))) & 31;
            write!(f, "{}", char::from(ALPHABET[value as usize]))?;
        }
        Ok(())
    }
}

fn exporter(conn: &Connection) -> Result<[u8; 32], NetError> {
    let mut out = [0u8; 32];
    conn.export_keying_material(&mut out, pairing::EXPORTER_LABEL, b"")
        .map_err(|_| NetError::Tls("can't derive the connection's exporter value".into()))?;
    Ok(out)
}

/// What a waiting machine offers the admin device.
pub struct Offer<'a> {
    /// The name it asks for.
    pub name: String,
    /// What the person called it, as typed, when that says more than
    /// `name` ("Mom's iPhone").
    pub label: Option<String>,
    /// Where its host is found (`desk:47600`), when it shares its screen:
    /// its TLS key is then a host key, and it names the key it views with
    /// in [`Offer::viewer`]. `None` for a machine that only views: its TLS
    /// key is its viewing key.
    pub host_at: Option<String>,
    /// The key this machine views with, beside a host key.
    pub viewer: Option<&'a Identity>,
    /// A machine whose host is a system service, which holds its key
    /// apart: its TLS key is then its viewing key, and this is the
    /// service's word that it may pair the computer in.
    pub vouch: Option<pace_protocol::control::HostVouch>,
}

impl Offer<'_> {
    /// The key the machine views with: its TLS key `own`, unless it shares
    /// with that key.
    fn viewing_key(&self, own: Fingerprint) -> Option<Fingerprint> {
        match (&self.host_at, &self.vouch) {
            (None, _) | (Some(_), Some(_)) => Some(own),
            (Some(_), None) => self.viewer.map(Identity::fingerprint),
        }
    }

    /// The key its host shows, when it shares its screen.
    fn host_key(&self, own: Fingerprint) -> Option<Fingerprint> {
        self.host_at.as_ref()?;
        match &self.vouch {
            Some(vouch) => crate::rekey::vouched_key(vouch),
            None => Some(own),
        }
    }
}

/// How one caller at a waiting machine fared.
pub enum Heard {
    /// In the fleet now; with the root key, when the roster makes this
    /// machine an admin device.
    Joined(Box<Fleet>, Option<Box<RootKey>>),
    /// The code was wrong; this many tries are left.
    WrongCode(u32),
    /// The caller did not come to add this machine.
    NotJoining,
}

/// The waiting machine's side, for one caller that Tailscale (where it can
/// be asked) already admitted. `own` is the key it listens with, `peer`
/// the caller's.
///
/// `attempts` is shared by every caller heard at once, and a guess is
/// counted at the one moment it is judged: however many callers send a
/// proof at the same instant, [`pairing::ATTEMPTS`] wrong ones are judged
/// and no more.
pub async fn wait(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    offer: &Offer<'_>,
    code: &JoinCode,
    attempts: &Mutex<Attempts>,
) -> Result<Heard, NetError> {
    wait_saving(conn, dir, own, peer, offer, code, attempts, |_| async {
        Ok(())
    })
    .await
}

/// How a waiting machine's refusal begins when it did not keep the fleet
/// key it was handed ([`wait_saving`]).
pub const KEY_NOT_KEPT: &str = "this device didn't keep the fleet key, so it didn't join";

/// Like [`wait`], but keeps any root key handed over with `save_root`
/// before the fleet's files are written or the admin device is told the
/// join is done, as [`join_via_invite_saving`] does: a key that could not
/// be kept (the person declined the system's prompt, or the app was closed
/// while it asked) joins nothing, here or on the admin device, so no
/// roster ever calls this device an admin device that holds no key.
#[allow(clippy::too_many_arguments)]
pub async fn wait_saving<S, SFut>(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    offer: &Offer<'_>,
    code: &JoinCode,
    attempts: &Mutex<Attempts>,
    save_root: S,
) -> Result<Heard, NetError>
where
    S: FnOnce(&RootKey) -> SFut,
    SFut: std::future::Future<Output = Result<(), String>>,
{
    let (mut send, mut recv_stream) = conn.accept_bi().await?;
    match recv(&mut recv_stream).await? {
        Control::FleetHello {
            version,
            purpose: Purpose::Join,
            ..
        } if version == VERSION => {}
        Control::FleetHello { version, .. } | Control::Hello { version, .. }
            if version != VERSION =>
        {
            let reason =
                format!("this device speaks protocol version {VERSION}, the caller {version}");
            refuse(&mut send, &reason).await;
            return Ok(Heard::NotJoining);
        }
        _ => {
            refuse_join(&mut send, JoinRefusal::NotWaiting, "").await;
            return Ok(Heard::NotJoining);
        }
    }
    if !attempts.lock().unwrap_or_else(|e| e.into_inner()).allowed() {
        refuse_join(&mut send, JoinRefusal::CodeSpent, "").await;
        return Ok(Heard::WrongCode(0));
    }
    let admin_msg = match recv(&mut recv_stream).await? {
        Control::PairStart { spake, .. } => spake,
        _ => {
            refuse(&mut send, "expected a pairing message").await;
            return Err(NetError::Control("expected a pairing message".into()));
        }
    };
    let (pake, own_msg) = pairing::start(Side::Joiner, &code.password(), &peer, &own);
    send_control(
        &mut send,
        &Control::PairStart {
            name: offer.name.clone(),
            spake: own_msg,
            host: offer.host_at.clone(),
            label: offer.label.clone(),
            key: None,
        },
    )
    .await?;
    let exported = exporter(conn)?;
    let proofs = pake.finish(&admin_msg, &exported);
    let mac = match recv(&mut recv_stream).await? {
        Control::PairConfirm { mac, .. } => mac,
        _ => {
            refuse(&mut send, "expected a pairing proof").await;
            return Err(NetError::Control("expected a pairing proof".into()));
        }
    };
    // Judged and counted in one step, with the count held: a proof that
    // arrives when the tries are spent is not judged at all.
    let judged = {
        let mut attempts = attempts.lock().unwrap_or_else(|e| e.into_inner());
        if !attempts.allowed() {
            None
        } else {
            Some(match proofs {
                Ok(p) if p.check(&mac) => Ok(p),
                _ => Err(attempts.failed()),
            })
        }
    };
    let proofs = match judged {
        Some(Ok(p)) => p,
        Some(Err(left)) => {
            refuse_join(&mut send, JoinRefusal::WrongCode, "").await;
            return Ok(Heard::WrongCode(left));
        }
        None => {
            refuse_join(&mut send, JoinRefusal::CodeSpent, "").await;
            return Ok(Heard::WrongCode(0));
        }
    };
    let viewer = match (&offer.host_at, offer.viewer) {
        (Some(_), Some(v)) => {
            Some(pairing::viewer_proof(v, &exported).map_err(|e| NetError::Fleet(e.to_string()))?)
        }
        _ => None,
    };
    send_control(
        &mut send,
        &Control::PairConfirm {
            mac: proofs.mine(),
            viewer,
            vouch: offer.vouch.clone(),
        },
    )
    .await?;
    let signed = match recv(&mut recv_stream).await? {
        Control::Roster { signed } => signed,
        // The admin refused after the code checked (a name in use): say
        // why, and keep waiting with the same code.
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        _ => {
            refuse(&mut send, "expected the fleet's list").await;
            return Err(NetError::Control("expected the fleet's list".into()));
        }
    };
    // The admin proved it knows the code shown here, on this connection:
    // the root key it names is the fleet's.
    let checked = claimed_root(&signed).and_then(|root| {
        let roster = root.verify(&signed)?;
        Ok((root, roster))
    });
    let (root, roster) = match checked {
        Ok(ok) => ok,
        Err(e) => {
            refuse(&mut send, &format!("the fleet's list was refused: {e}")).await;
            return Err(fleet_err(e));
        }
    };
    let viewing = offer.viewing_key(own);
    let listed = offer.host_key(own).is_some_and(|h| roster.trusts_host(&h))
        || viewing.is_some_and(|v| roster.admits_viewer(&v));
    if !listed {
        refuse(&mut send, "the fleet's list doesn't list this device").await;
        return Err(NetError::Fleet(
            "the fleet's list the admin device sent doesn't list this device".into(),
        ));
    }
    let held = match dir.load() {
        Ok(held) => held,
        Err(e) => {
            refuse(&mut send, &e.to_string()).await;
            return Err(fleet_err(e));
        }
    };
    if let Some(held) = &held
        && held.root != root
    {
        let why = format!(
            "this device is in another fleet ({}); leave it first",
            held.id()
        );
        refuse(&mut send, &why).await;
        return Err(NetError::Fleet(why));
    }
    // The roster makes this machine's viewing key an admin device: the
    // root key follows on this connection.
    let admin = viewing.filter(|v| made_admin(&roster, v));
    let root_key = if let Some(viewing) = admin {
        match recv_control(&mut recv_stream).await? {
            Some(Control::RootKey { pkcs8 }) => {
                match accept_root_key(&root, &roster, &viewing, &pkcs8) {
                    Ok(key) => Some(Box::new(key)),
                    Err(reason) => {
                        refuse(&mut send, &format!("didn't take the fleet key: {reason}")).await;
                        return Err(NetError::Fleet(format!(
                            "didn't take the fleet key: {reason}"
                        )));
                    }
                }
            }
            // Said, not left as a stream that ends: the admin device then
            // reads why, and so does the person here.
            _ => {
                let why = "the fleet's list makes this device an admin device, but the fleet key \
                           didn't come with it, so this device didn't join. Add it again on the \
                           admin device";
                refuse(&mut send, why).await;
                return Err(NetError::Fleet(why.into()));
            }
        }
    } else {
        None
    };
    if let Some(ref key) = root_key
        && let Err(why) = save_root(key).await
    {
        refuse_join(&mut send, JoinRefusal::KeyNotKept, &why).await;
        return Err(NetError::JoinRefused(JoinRefusal::KeyNotKept, why));
    }
    let taken = match held {
        None => dir.create(&root, &signed),
        Some(_) => dir.adopt(&signed),
    };
    let fleet = match taken {
        Ok(fleet) => fleet,
        Err(e) => {
            refuse(&mut send, &e.to_string()).await;
            return Err(fleet_err(e));
        }
    };
    send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: fleet.roster.version,
            fleet: Some(fleet.id()),
        },
    )
    .await?;
    finish(&mut send).await;
    Ok(Heard::Joined(Box::new(fleet), root_key))
}

/// The machine's next message, for the admin device. A machine that ends
/// the pairing without a word is said to have done that, with what the
/// person can do: "the peer closed the fleet exchange early" told them
/// nothing.
async fn from_machine(stream: &mut quinn::RecvStream) -> Result<Control, NetError> {
    recv_control(stream).await?.ok_or_else(|| {
        NetError::Fleet(
            "the device stopped partway through joining and didn't say why; nothing was added. If \
             it still shows its code, add it again; otherwise start joining on it again for a new \
             code"
                .into(),
        )
    })
}

/// Tells the machine nothing was added, and why; the error to return.
async fn refused(send: &mut quinn::SendStream, why: String) -> NetError {
    refuse(send, &format!("the admin device added nothing: {why}")).await;
    NetError::Fleet(why)
}

/// Whether `roster` makes the viewing key `viewer` an admin device.
fn made_admin(roster: &Roster, viewer: &Fingerprint) -> bool {
    roster
        .members
        .iter()
        .any(|m| m.admin && m.viewer == Some(*viewer))
}

/// What a joining machine makes of the root key it was handed: kept only
/// if it is the key that signed the roster, and that roster makes this
/// machine's viewing key an admin device.
pub fn accept_root_key(
    root: &crate::fleet::RootPublic,
    roster: &Roster,
    viewer: &Fingerprint,
    pkcs8: &[u8],
) -> Result<RootKey, String> {
    let key = RootKey::from_pkcs8(pkcs8).map_err(|e| format!("the key sent isn't one: {e}"))?;
    if key.public() != *root {
        return Err("the key sent isn't this fleet key".into());
    }
    if !made_admin(roster, viewer) {
        return Err("the fleet's list sent with the key doesn't make this device an admin".into());
    }
    Ok(key)
}

/// Why a machine that only views is not added as host only.
pub const NOT_SHARING: &str = "it isn't sharing its screen, so it can't be host only. Turn on Share \
     This Computer's Screen on it (`pace join --share`), then join again";

/// What the person adding a machine chose.
#[derive(Debug, Clone, Default)]
pub struct Choices {
    /// Its name in the fleet; by default the one it asks for.
    pub name: Option<String>,
    /// What a person reads as its name, as the person adding it typed it;
    /// by default what the machine asked for.
    pub label: Option<String>,
    /// Take the keys of the member already called that.
    pub replace: bool,
    /// Never make it an admin device. A machine that shares its screen is
    /// never made one here.
    pub no_admin: bool,
    /// Add a computer as host only: the fleet's devices open it, and it
    /// opens none of them. A machine that does not share its screen is
    /// refused.
    pub host_only: bool,
    /// Where this admin device answers for the fleet's roster
    /// ([`crate::door`]), written beside its name in the roster it signs,
    /// so a machine added before the fleet has a computer can still hear.
    pub door: Option<std::net::SocketAddr>,
}

/// A machine an admin device added.
#[derive(Debug)]
pub struct Added {
    /// Its name in the fleet.
    pub name: String,
    pub fleet: Fleet,
    /// Its host key, when it shares its screen.
    pub host: Option<Fingerprint>,
    /// The key it views with, when it can open the fleet's computers.
    pub viewer: Option<Fingerprint>,
    /// It was made an admin device and handed the root key.
    pub admin: bool,
    /// The member whose keys it took, when told to replace one.
    pub replaced: Option<Clash>,
}

/// The admin device's side: proves it knows `code`, signs the machine
/// into the roster as `choices` say, hands it the roster, and the root key
/// when it made it an admin device. `peer` is the machine's TLS key;
/// `tailnet` its tailnet address when Tailscale vouched for it.
///
/// A member already called that name keeps its keys unless
/// `choices.replace`: without it, adding that would replace one of them is
/// refused with [`NetError::NameTaken`], the machine is told, and nothing
/// is added. It keeps waiting with the same code, so the person can try
/// again.
#[allow(clippy::too_many_arguments)]
pub async fn add(
    conn: &Connection,
    dir: &FleetDir,
    root: &RootKey,
    own: Fingerprint,
    peer: Fingerprint,
    code: &JoinCode,
    choices: &Choices,
    tailnet: Option<std::net::IpAddr>,
    now: u64,
) -> Result<Added, NetError> {
    let fleet = dir
        .load()
        .map_err(fleet_err)?
        .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?;
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Join,
            fleet: Some(fleet.state()),
            invite: None,
        },
    )
    .await?;
    let (pake, admin_msg) = pairing::start(Side::Admin, &code.password(), &own, &peer);
    send_control(
        &mut send,
        &Control::PairStart {
            name: String::new(),
            spake: admin_msg,
            host: None,
            label: None,
            key: None,
        },
    )
    .await?;
    let (asked, joiner_msg, host_at, asked_label) = match from_machine(&mut recv_stream).await? {
        Control::PairStart {
            name,
            spake,
            host,
            label,
            key: None,
        } => (name, spake, host, label),
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the code: {other:?}"
            )));
        }
    };
    let exported = exporter(conn)?;
    let proofs = pake
        .finish(&joiner_msg, &exported)
        .map_err(|e| NetError::Fleet(e.to_string()))?;
    send_control(
        &mut send,
        &Control::PairConfirm {
            mac: proofs.mine(),
            viewer: None,
            vouch: None,
        },
    )
    .await?;
    let (named_viewer, vouched) = match from_machine(&mut recv_stream).await? {
        Control::PairConfirm { mac, viewer, vouch } if proofs.check(&mac) => {
            let viewer = match viewer {
                None => None,
                Some(key) => match pairing::check_viewer(&key, &exported) {
                    Some(v) => Some(v),
                    None => {
                        let why = "the device named a viewing key it didn't prove it holds; \
                                   nothing was added";
                        refuse(&mut send, why).await;
                        return Err(NetError::Fleet(why.into()));
                    }
                },
            };
            // Its TLS key is the viewing key the service vouched for.
            let vouched = match vouch {
                None => None,
                Some(vouch) => match crate::rekey::check_vouch(&vouch, &peer, now) {
                    Some(v) => Some(v),
                    None => {
                        let why = "the device's system service didn't vouch for it, or the \
                                   approval ran out; nothing was added. On that computer, start \
                                   joining again";
                        refuse(&mut send, why).await;
                        return Err(NetError::Fleet(why.into()));
                    }
                },
            };
            (viewer, vouched)
        }
        Control::PairConfirm { .. } => {
            return Err(NetError::Fleet(
                "the device that answered didn't prove it knows the code: not the one that showed \
                 it"
                .into(),
            ));
        }
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the code: {other:?}"
            )));
        }
    };
    // From here the machine proved the code on this connection, and what
    // it said on it is its own.
    let shares = host_at.is_some();
    let (host, viewer) = match (shares, vouched) {
        (true, Some(service)) => (Some(service), Some(peer)),
        (true, None) => (Some(peer), named_viewer),
        (false, _) => (None, Some(peer)),
    };
    let name = match &choices.name {
        Some(name) if valid_name(name) => name.clone(),
        Some(name) => {
            return Err(refused(&mut send, format!("{name:?} can't name a device")).await);
        }
        None if valid_name(&asked) => asked,
        None => {
            return Err(refused(
                &mut send,
                format!(
                    "the device's name {:?} can't name a device; choose one",
                    pace_protocol::text::shown(&asked)
                ),
            )
            .await);
        }
    };
    if choices.host_only && !shares {
        return Err(refused(&mut send, NOT_SHARING.to_owned()).await);
    }
    // Adding never re-keys the admin's own entry.
    if let Some(mine) = fleet.roster.member(&name)
        && mine.viewer == Some(own)
    {
        return Err(refused(
            &mut send,
            format!(
                "{name} is this device's own name in the fleet; give the new device another name"
            ),
        )
        .await);
    }
    // A removed key stays removed, whatever name it comes back under.
    if let Some(key) = host
        .into_iter()
        .chain(viewer)
        .find(|k| fleet.roster.is_removed(k))
    {
        return Err(refused(&mut send, FleetError::KeyRemoved(key).to_string()).await);
    }
    // Nor does it take another member's keys by its name, unless told to.
    let replaced = match host {
        Some(host) => fleet.roster.pairing_clash(&name, host, viewer),
        None => viewer.and_then(|v| fleet.roster.viewer_clash(&name, v)),
    };
    if let Some(clash) = replaced.clone().filter(|_| !choices.replace) {
        let error = NetError::NameTaken(clash);
        refuse(
            &mut send,
            &format!("the admin device added nothing: {error}"),
        )
        .await;
        return Err(error);
    }
    let make_admin = !shares && !choices.no_admin;
    let mut roster = fleet.roster.clone();
    let enrolled = match host {
        Some(host) => roster.pair(
            &name,
            host,
            viewer,
            host_at.clone(),
            replaced.is_some(),
            now,
        ),
        None => roster.admit(&name, peer, replaced.is_some(), now),
    };
    let enrolled = enrolled.and_then(|()| match choices.host_only {
        true => roster.pair_host_only(&name, viewer),
        false => Ok(()),
    });
    if let Err(e) = enrolled {
        return Err(refused(&mut send, e.to_string()).await);
    }
    if let Some(ip) = tailnet {
        roster.set_tailnet(&name, ip);
    }
    // What a person called it, typed here or there. One that can't be
    // shown is left out: the name still says who it is.
    let label = match &choices.name {
        Some(_) => choices.label.clone(),
        None => choices.label.clone().or(asked_label),
    };
    let _ = roster.set_label(&name, label.as_deref());
    if make_admin && let Some(member) = roster.members.iter_mut().find(|m| m.viewer == Some(peer)) {
        member.admin = true;
    }
    // The key goes with what the roster says, never with what was meant:
    // the machine reads the same roster and waits for the key exactly when
    // it marks its viewing key an admin device's (protocol section 10.5,
    // step 6). The two once differed, for a device that took an admin
    // device's name without being made one: it waited for a key that never
    // came, and nothing could replace that member.
    let hand_key = viewer.is_some_and(|v| made_admin(&roster, &v));
    if let Some(door) = choices.door
        && let Some(me) = roster.members.iter_mut().find(|m| m.viewer == Some(own))
    {
        me.door = Some(door);
    }
    roster.advance(&fleet.roster, &own);
    let signed = root.sign(&roster).map_err(fleet_err)?;
    send_control(
        &mut send,
        &Control::Roster {
            signed: signed.clone(),
        },
    )
    .await?;
    if hand_key {
        // Only to the machine that proved the code on this very
        // connection, and over it.
        send_control(
            &mut send,
            &Control::RootKey {
                pkcs8: root.pkcs8().to_vec(),
            },
        )
        .await?;
    }
    let _ = send.finish();
    match from_machine(&mut recv_stream).await? {
        Control::FleetDone { .. } => {}
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the fleet's list: {other:?}"
            )));
        }
    }
    let fleet = dir.adopt(&signed).map_err(fleet_err)?;
    let viewer = viewer.filter(|v| fleet.roster.admits_viewer(v));
    Ok(Added {
        name,
        fleet,
        host,
        viewer,
        admin: hand_key,
        replaced,
    })
}

/// A joining device that proved an admin device's pairing invite secret and is now
/// waiting for explicit approval on the admin device.
#[derive(Debug, Clone)]
pub struct PendingJoin {
    /// The name the joining device asked for.
    pub name: String,
    /// What the person called it there, as typed, when that says more.
    pub label: Option<String>,
    /// Where its host is found when it shares its screen.
    pub host_at: Option<String>,
    /// Whether this device shares its screen (hosts never receive the root key).
    pub shares: bool,
    /// Its TLS device key fingerprint.
    pub peer: Fingerprint,
    /// Its tailnet IP when Tailscale vouched for the caller.
    pub tailnet: Option<std::net::IpAddr>,
}

/// How one caller to an admin device's pairing invite fared.
#[derive(Debug)]
pub enum InviteHeard {
    /// Approved by the admin device and added to the fleet.
    Added(Box<Added>),
    /// The admin device declined (or closed the invite) after the code verified.
    Declined,
    /// The code was wrong; this many tries are left.
    WrongCode(u32),
    /// The caller did not come to accept a pairing invite.
    NotInvite,
}

/// The admin device's decision in [`accept_invite`] after verifying the pairing code.
pub enum InviteDecision {
    /// Approved by the person on the admin device with the unlocked fleet key.
    Approve(Box<RootKey>, Choices),
    /// Explicitly declined (or canceled) by the person on the admin device.
    Decline,
    /// The person approved, but unlocking the fleet root key failed or was canceled.
    AuthFailed,
}

/// The admin device's side of a single-use pairing invite (`Purpose::PairInvite`).
///
/// The joining device dials the admin device, proves the invite code's secret via
/// SPAKE2 bound to this TLS connection, and then pauses while `approve` asks
/// the person on the admin device to confirm (and pick a role). Only after
/// `approve` returns [`InviteDecision::Approve`] is the roster signed and sent.
#[allow(clippy::too_many_arguments)]
pub async fn accept_invite<F, Fut>(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    code: &JoinCode,
    attempts: &Mutex<Attempts>,
    tailnet: Option<std::net::IpAddr>,
    now: u64,
    approve: F,
) -> Result<InviteHeard, NetError>
where
    F: FnOnce(PendingJoin) -> Fut,
    Fut: std::future::Future<Output = InviteDecision>,
{
    let handshake = async {
        let (mut send, mut recv_stream) = conn.accept_bi().await?;
        match recv(&mut recv_stream).await? {
            Control::FleetHello {
                version,
                purpose: Purpose::PairInvite,
                ..
            } if version == VERSION => {}
            Control::FleetHello { version, .. } | Control::Hello { version, .. }
                if version != VERSION =>
            {
                let reason =
                    format!("this device speaks protocol version {VERSION}, the caller {version}");
                refuse(&mut send, &reason).await;
                return Ok(Err(InviteHeard::NotInvite));
            }
            _ => {
                refuse_join(&mut send, JoinRefusal::NotWaiting, "").await;
                return Ok(Err(InviteHeard::NotInvite));
            }
        }
        if !attempts.lock().unwrap_or_else(|e| e.into_inner()).allowed() {
            refuse_join(&mut send, JoinRefusal::CodeSpent, "").await;
            return Ok(Err(InviteHeard::WrongCode(0)));
        }
        let (asked, joiner_msg, host_at, asked_label) = match recv(&mut recv_stream).await? {
            Control::PairStart {
                name,
                spake,
                host,
                label,
                key: None,
            } => (name, spake, host, label),
            _ => {
                refuse(&mut send, "expected a pairing message").await;
                return Err(NetError::Control("expected a pairing message".into()));
            }
        };
        let (pake, admin_msg) = pairing::start(Side::Admin, &code.invite_password(), &own, &peer);
        send_control(
            &mut send,
            &Control::PairStart {
                name: String::new(),
                spake: admin_msg,
                host: None,
                label: None,
                key: None,
            },
        )
        .await?;
        let exported = exporter(conn)?;
        let proofs = pake.finish(&joiner_msg, &exported);
        let (mac, viewer_proof, vouch) = match recv(&mut recv_stream).await? {
            Control::PairConfirm { mac, viewer, vouch } => (mac, viewer, vouch),
            _ => {
                refuse(&mut send, "expected a pairing proof").await;
                return Err(NetError::Control("expected a pairing proof".into()));
            }
        };
        let judged = {
            let mut attempts = attempts.lock().unwrap_or_else(|e| e.into_inner());
            if !attempts.allowed() {
                None
            } else {
                Some(match proofs {
                    Ok(p) if p.check(&mac) => Ok(p),
                    _ => Err(attempts.failed()),
                })
            }
        };
        let proofs = match judged {
            Some(Ok(p)) => p,
            Some(Err(left)) => {
                refuse_join(&mut send, JoinRefusal::WrongCode, "").await;
                return Ok(Err(InviteHeard::WrongCode(left)));
            }
            None => {
                refuse_join(&mut send, JoinRefusal::CodeSpent, "").await;
                return Ok(Err(InviteHeard::WrongCode(0)));
            }
        };
        let named_viewer = match viewer_proof {
            None => None,
            Some(key) => match pairing::check_viewer(&key, &exported) {
                Some(v) => Some(v),
                None => {
                    let why = "the device named a viewing key it didn't prove it holds; nothing \
                               was added";
                    refuse(&mut send, why).await;
                    return Err(NetError::Fleet(why.into()));
                }
            },
        };
        let vouched = match vouch {
            None => None,
            Some(vouch) => match crate::rekey::check_vouch(&vouch, &peer, now) {
                Some(v) => Some(v),
                None => {
                    let why = "the device's system service didn't vouch for it, or the approval \
                               ran out; nothing was added";
                    refuse(&mut send, why).await;
                    return Err(NetError::Fleet(why.into()));
                }
            },
        };
        // Confirm the admin device's MAC right away so the joiner knows the scan worked
        // and can display "Waiting for approval on your computer…".
        send_control(
            &mut send,
            &Control::PairConfirm {
                mac: proofs.mine(),
                viewer: None,
                vouch: None,
            },
        )
        .await?;
        Ok(Ok((
            send,
            recv_stream,
            asked,
            asked_label,
            host_at,
            named_viewer,
            vouched,
        )))
    };
    let (mut send, mut recv_stream, asked, asked_label, host_at, named_viewer, vouched) =
        match tokio::time::timeout(std::time::Duration::from_secs(15), handshake).await {
            Ok(Ok(Ok(parts))) => parts,
            Ok(Ok(Err(early))) => return Ok(early),
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(NetError::Control("pairing handshake timed out".into())),
        };

    let shares = host_at.is_some();
    let pending = PendingJoin {
        name: asked.clone(),
        label: asked_label.clone(),
        host_at: host_at.clone(),
        shares,
        peer,
        tailnet,
    };
    let (root, choices) = match approve(pending).await {
        InviteDecision::Approve(root, choices) => (*root, choices),
        InviteDecision::Decline => {
            refuse_join(&mut send, JoinRefusal::Declined, "").await;
            return Ok(InviteHeard::Declined);
        }
        InviteDecision::AuthFailed => {
            refuse_join(&mut send, JoinRefusal::KeyLocked, "").await;
            return Ok(InviteHeard::Declined);
        }
    };

    let fleet = dir
        .load()
        .map_err(fleet_err)?
        .ok_or_else(|| NetError::Fleet("this device isn't in a fleet".into()))?;
    let (host, viewer) = match (shares, vouched) {
        (true, Some(service)) => (Some(service), Some(peer)),
        (true, None) => (Some(peer), named_viewer),
        (false, _) => (None, Some(peer)),
    };
    let name = match &choices.name {
        Some(name) if valid_name(name) => name.clone(),
        Some(name) => {
            return Err(refused(&mut send, format!("{name:?} can't name a device")).await);
        }
        None if valid_name(&asked) => asked,
        None => {
            return Err(refused(
                &mut send,
                format!(
                    "the device's name {:?} can't name a device; choose one",
                    pace_protocol::text::shown(&asked)
                ),
            )
            .await);
        }
    };
    if choices.host_only && !shares {
        return Err(refused(&mut send, NOT_SHARING.to_owned()).await);
    }
    if let Some(mine) = fleet.roster.member(&name)
        && mine.viewer == Some(own)
    {
        return Err(refused(
            &mut send,
            format!(
                "{name} is this device's own name in the fleet; give the new device another name"
            ),
        )
        .await);
    }
    if let Some(key) = host
        .into_iter()
        .chain(viewer)
        .find(|k| fleet.roster.is_removed(k))
    {
        return Err(refused(&mut send, FleetError::KeyRemoved(key).to_string()).await);
    }
    let replaced = match host {
        Some(host) => fleet.roster.pairing_clash(&name, host, viewer),
        None => viewer.and_then(|v| fleet.roster.viewer_clash(&name, v)),
    };
    if let Some(clash) = replaced.clone().filter(|_| !choices.replace) {
        let error = NetError::NameTaken(clash);
        refuse(
            &mut send,
            &format!("the admin device added nothing: {error}"),
        )
        .await;
        return Err(error);
    }
    let make_admin = !shares && !choices.no_admin;
    let mut roster = fleet.roster.clone();
    let enrolled = match host {
        Some(host) => roster.pair(
            &name,
            host,
            viewer,
            host_at.clone(),
            replaced.is_some(),
            now,
        ),
        None => roster.admit(&name, peer, replaced.is_some(), now),
    };
    let enrolled = enrolled.and_then(|()| match choices.host_only {
        true => roster.pair_host_only(&name, viewer),
        false => Ok(()),
    });
    if let Err(e) = enrolled {
        return Err(refused(&mut send, e.to_string()).await);
    }
    if let Some(ip) = tailnet {
        roster.set_tailnet(&name, ip);
    }
    // What a person called it, typed here or there. One that can't be
    // shown is left out: the name still says who it is.
    let label = match &choices.name {
        Some(_) => choices.label.clone(),
        None => choices.label.clone().or(asked_label),
    };
    let _ = roster.set_label(&name, label.as_deref());
    if make_admin && let Some(member) = roster.members.iter_mut().find(|m| m.viewer == Some(peer)) {
        member.admin = true;
    }
    let hand_key = viewer.is_some_and(|v| made_admin(&roster, &v));
    if let Some(door) = choices.door
        && let Some(me) = roster.members.iter_mut().find(|m| m.viewer == Some(own))
    {
        me.door = Some(door);
    }
    roster.advance(&fleet.roster, &own);
    let signed = root.sign(&roster).map_err(fleet_err)?;
    send_control(
        &mut send,
        &Control::Roster {
            signed: signed.clone(),
        },
    )
    .await?;
    if hand_key {
        send_control(
            &mut send,
            &Control::RootKey {
                pkcs8: root.pkcs8().to_vec(),
            },
        )
        .await?;
    }
    let _ = send.finish();
    match from_machine(&mut recv_stream).await? {
        Control::FleetDone { .. } => {}
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the fleet's list: {other:?}"
            )));
        }
    }
    let fleet = dir.adopt(&signed).map_err(fleet_err)?;
    let viewer = viewer.filter(|v| fleet.roster.admits_viewer(v));
    Ok(InviteHeard::Added(Box::new(Added {
        name,
        fleet,
        host,
        viewer,
        admin: hand_key,
        replaced,
    })))
}

/// The joining device's side of an admin device's pairing invite
/// (`Purpose::PairInvite`).
///
/// Dials the admin device, proves `code`, notifies `on_waiting` once the code is
/// verified and approval is pending on the admin device, and adopts the signed
/// roster (plus the root key if approved as an admin device). The tests'
/// way in: every app keeps the key first ([`join_via_invite_saving`]).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub async fn join_via_invite(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    offer: &Offer<'_>,
    code: &JoinCode,
    on_waiting: impl FnMut(),
) -> Result<(Box<Fleet>, Option<Box<RootKey>>), NetError> {
    join_via_invite_saving(conn, dir, own, peer, offer, code, on_waiting, |_| async {
        Ok(())
    })
    .await
}

/// The joining device's side of an admin device's pairing invite: dials
/// the admin device, proves `code`, notifies `on_waiting` once the code is
/// verified and approval is pending, and adopts the signed roster. Any
/// fleet root key handed over goes to `save_root` BEFORE the fleet roster
/// is written or `FleetDone` acknowledged.
/// Callers with an external root-key store (iOS Keychain, Android Keystore)
/// use this so a cancelled or failed save never leaves an orphaned roster on
/// disk without its root key.
#[allow(clippy::too_many_arguments)]
pub async fn join_via_invite_saving<S, SFut>(
    conn: &Connection,
    dir: &FleetDir,
    own: Fingerprint,
    peer: Fingerprint,
    offer: &Offer<'_>,
    code: &JoinCode,
    mut on_waiting: impl FnMut(),
    save_root: S,
) -> Result<(Box<Fleet>, Option<Box<RootKey>>), NetError>
where
    S: FnOnce(&RootKey) -> SFut,
    SFut: std::future::Future<Output = Result<(), String>>,
{
    let (mut send, mut recv_stream) = conn.open_bi().await?;
    send_control(
        &mut send,
        &Control::FleetHello {
            version: VERSION,
            purpose: Purpose::PairInvite,
            fleet: None,
            invite: None,
        },
    )
    .await?;
    let (pake, own_msg) = pairing::start(Side::Joiner, &code.invite_password(), &peer, &own);
    send_control(
        &mut send,
        &Control::PairStart {
            name: offer.name.clone(),
            spake: own_msg,
            host: offer.host_at.clone(),
            label: offer.label.clone(),
            key: None,
        },
    )
    .await?;
    let admin_msg = match recv(&mut recv_stream).await? {
        Control::PairStart { spake, .. } => spake,
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the pairing invite: {other:?}"
            )));
        }
    };
    let exported = exporter(conn)?;
    let proofs = pake
        .finish(&admin_msg, &exported)
        .map_err(|e| NetError::Fleet(e.to_string()))?;
    let viewer = match (&offer.host_at, offer.viewer) {
        (Some(_), Some(v)) => {
            Some(pairing::viewer_proof(v, &exported).map_err(|e| NetError::Fleet(e.to_string()))?)
        }
        _ => None,
    };
    send_control(
        &mut send,
        &Control::PairConfirm {
            mac: proofs.mine(),
            viewer,
            vouch: offer.vouch.clone(),
        },
    )
    .await?;
    match recv(&mut recv_stream).await? {
        Control::PairConfirm { mac, .. } if proofs.check(&mac) => {}
        Control::PairConfirm { .. } => {
            return Err(NetError::Fleet(
                "the device that answered didn't prove it knows the pairing code".into(),
            ));
        }
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        other => {
            return Err(NetError::Control(format!(
                "unexpected answer to the pairing proof: {other:?}"
            )));
        }
    }
    on_waiting();
    let signed = match recv(&mut recv_stream).await? {
        Control::Roster { signed } => signed,
        Control::Bye { reason } => return Err(NetError::Refused(reason)),
        Control::JoinRefused { why, detail } => return Err(NetError::JoinRefused(why, detail)),
        _ => {
            refuse(&mut send, "expected the fleet's list").await;
            return Err(NetError::Control("expected the fleet's list".into()));
        }
    };
    let checked = claimed_root(&signed).and_then(|root| {
        let roster = root.verify(&signed)?;
        Ok((root, roster))
    });
    let (root, roster) = match checked {
        Ok(ok) => ok,
        Err(e) => {
            refuse(&mut send, &format!("the fleet's list was refused: {e}")).await;
            return Err(fleet_err(e));
        }
    };
    let viewing = offer.viewing_key(own);
    let listed = offer.host_key(own).is_some_and(|h| roster.trusts_host(&h))
        || viewing.is_some_and(|v| roster.admits_viewer(&v));
    if !listed {
        refuse(&mut send, "the fleet's list doesn't list this device").await;
        return Err(NetError::Fleet(
            "the fleet's list the admin device sent doesn't list this device".into(),
        ));
    }
    let held = match dir.load() {
        Ok(held) => held,
        Err(e) => {
            refuse(&mut send, &e.to_string()).await;
            return Err(fleet_err(e));
        }
    };
    if let Some(held) = &held
        && held.root != root
    {
        let why = format!(
            "this device is in another fleet ({}); leave it first",
            held.id()
        );
        refuse(&mut send, &why).await;
        return Err(NetError::Fleet(why));
    }
    let admin = viewing.filter(|v| made_admin(&roster, v));
    let root_key = if let Some(viewing) = admin {
        match recv_control(&mut recv_stream).await? {
            Some(Control::RootKey { pkcs8 }) => {
                match accept_root_key(&root, &roster, &viewing, &pkcs8) {
                    Ok(key) => Some(Box::new(key)),
                    Err(reason) => {
                        refuse(&mut send, &format!("didn't take the fleet key: {reason}")).await;
                        return Err(NetError::Fleet(format!(
                            "didn't take the fleet key: {reason}"
                        )));
                    }
                }
            }
            _ => {
                let why = "the fleet's list makes this device an admin device, but the fleet key didn't \
                           come with it, so this device didn't join";
                refuse(&mut send, why).await;
                return Err(NetError::Fleet(why.into()));
            }
        }
    } else {
        None
    };
    if let Some(ref key) = root_key
        && let Err(why) = save_root(key).await
    {
        refuse(&mut send, &why).await;
        return Err(NetError::Fleet(why));
    }
    let taken = match held {
        None => dir.create(&root, &signed),
        Some(_) => dir.adopt(&signed),
    };
    let fleet = match taken {
        Ok(fleet) => fleet,
        Err(e) => {
            refuse(&mut send, &e.to_string()).await;
            return Err(fleet_err(e));
        }
    };
    send_control(
        &mut send,
        &Control::FleetDone {
            roster_version: fleet.roster.version,
            fleet: Some(fleet.id()),
        },
    )
    .await?;
    finish(&mut send).await;
    Ok((Box::new(fleet), root_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_invite_rejects_multibyte_utf8_without_panicking() {
        // Multibyte UTF-8 character straddling byte 18 (`PAIR_INVITE_PREFIX.len()`).
        assert!(JoinCode::parse_invite("paceremote://pai€").is_err());
        assert!(JoinCode::parse_invite("€€€€€€€€€€").is_err());
        assert!(JoinCode::parse_invite("paceremote://pair/€€€").is_err());
        let code = JoinCode::new("100.101.2.3:47602".parse().unwrap()).unwrap();
        let uri = code.invite_uri();
        assert_eq!(JoinCode::parse_invite(&uri).unwrap(), code);
        assert_eq!(JoinCode::parse_invite(&uri.to_uppercase()).unwrap(), code);
    }

    #[test]
    fn a_code_reads_back_as_it_was_written() {
        let tailnet = JoinCode::new("100.101.2.3:47602".parse().unwrap()).unwrap();
        let text = tailnet.to_string();
        assert_eq!(text.len(), 11, "{text}");
        assert_eq!(JoinCode::parse(&text).unwrap(), tailnet);
        assert_eq!(JoinCode::parse(&text.to_lowercase()).unwrap(), tailnet);
        assert_eq!(JoinCode::parse(&text.replace('-', " ")).unwrap(), tailnet);

        let loopback = JoinCode::new("127.0.4.9:49602".parse().unwrap()).unwrap();
        let text = loopback.to_string();
        assert_eq!(text.len(), 19, "{text}");
        assert_eq!(JoinCode::parse(&text).unwrap(), loopback);
        assert_eq!(loopback.addr(), "127.0.4.9:49602".parse().unwrap());

        // A tailnet address on another port takes the long form.
        let moved = JoinCode::new("100.101.2.3:40000".parse().unwrap()).unwrap();
        assert_eq!(JoinCode::parse(&moved.to_string()).unwrap(), moved);
        assert!(JoinCode::new("[fd7a::1]:47602".parse().unwrap()).is_err());
    }

    /// A typo is caught before anything is sent, so it spends none of the
    /// machine's tries.
    #[test]
    fn a_typo_is_caught() {
        let code = JoinCode::new("100.101.2.3:47602".parse().unwrap()).unwrap();
        let text: Vec<char> = code.to_string().chars().collect();
        let mut caught = 0;
        for i in (0..text.len()).filter(|i| text[*i] != '-') {
            let mut typo = text.clone();
            typo[i] = if typo[i] == 'Z' { 'Y' } else { 'Z' };
            let typo: String = typo.into_iter().collect();
            if JoinCode::parse(&typo).is_err() {
                caught += 1;
            }
        }
        // Five bits of check: most single-character slips are caught.
        assert!(caught >= 8, "{caught}");
        assert_eq!(JoinCode::parse("12345"), Err(CodeError::Length));
        assert_eq!(JoinCode::parse("UUUUU-UUUUU"), Err(CodeError::Letter));
    }

    /// Two codes for the same machine prove different things: the secret
    /// is what SPAKE2 is keyed by, and invite codes are domain-separated
    /// from joiner codes.
    #[test]
    fn only_the_secret_is_the_password() {
        let code = JoinCode::new("100.101.2.3:47602".parse().unwrap()).unwrap();
        assert_ne!(
            code.with_secret(1).password(),
            code.with_secret(2).password()
        );
        assert_ne!(code.password(), code.invite_password());
        let uri = code.invite_uri();
        assert!(uri.starts_with(PAIR_INVITE_PREFIX));
        assert_eq!(JoinCode::parse_invite(&uri).unwrap(), code);
        assert_eq!(JoinCode::parse_invite(&uri.to_uppercase()).unwrap(), code);
        assert_eq!(JoinCode::parse_invite(&code.to_string()).unwrap(), code);
    }

    #[tokio::test]
    async fn manager_invite_pairs_member_manager_declines_and_rejects_wrong_code() {
        use crate::{ClientPolicy, Listener, ServerTrust, connect};
        use std::sync::Arc;

        let dir_mgr = tempfile::tempdir().unwrap();
        let mgr_fleet_dir = FleetDir::new(dir_mgr.path());
        let mgr_id = Identity::generate().unwrap();
        let root = RootKey::generate().unwrap();
        let mut roster = Roster::new();
        roster
            .admit("desktop", mgr_id.fingerprint(), false, 1)
            .unwrap();
        roster.members[0].admin = true;
        let signed = root.sign(&roster).unwrap();
        mgr_fleet_dir.create(&root.public(), &signed).unwrap();

        let policy: ClientPolicy = Arc::new(|_| true);
        let listener = Listener::bind("127.0.0.1:0".parse().unwrap(), &mgr_id, policy).unwrap();
        let addr = listener.local_addr();
        let code = JoinCode::new(addr).unwrap();
        let wrong = code.with_secret(code.secret() ^ 1);

        // 1. Happy path: Member (no_admin = true)
        let dir_phone = tempfile::tempdir().unwrap();
        let phone_fleet_dir = FleetDir::new(dir_phone.path());
        let phone_id = Identity::generate().unwrap();
        let root_clone = RootKey::from_pkcs8(root.pkcs8()).unwrap();
        let code_a = code.clone();
        let dir_a = mgr_fleet_dir.clone();
        let own_a = mgr_id.fingerprint();
        let server = tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            let attempts = Mutex::new(Attempts::new());
            let res = accept_invite(
                &session.conn,
                &dir_a,
                own_a,
                session.peer,
                &code_a,
                &attempts,
                None,
                10,
                |pending| async move {
                    assert_eq!(pending.name, "my-phone");
                    assert!(!pending.shares);
                    InviteDecision::Approve(
                        Box::new(root_clone),
                        Choices {
                            no_admin: true,
                            ..Choices::default()
                        },
                    )
                },
            )
            .await
            .unwrap();
            (listener, res)
        });

        let client = connect(addr, &phone_id, ServerTrust::FirstUse)
            .await
            .unwrap();
        let mut saw_waiting = false;
        let offer = Offer {
            label: None,
            name: "my-phone".into(),
            host_at: None,
            viewer: None,
            vouch: None,
        };
        let (joined_fleet, got_root) = join_via_invite(
            &client.conn,
            &phone_fleet_dir,
            phone_id.fingerprint(),
            client.peer,
            &offer,
            &code,
            || saw_waiting = true,
        )
        .await
        .unwrap();
        assert!(saw_waiting);
        assert!(got_root.is_none());
        assert!(joined_fleet.roster.admits_viewer(&phone_id.fingerprint()));
        let (listener, heard) = server.await.unwrap();
        assert!(matches!(heard, InviteHeard::Added(a) if a.name == "my-phone" && !a.admin));

        // 2. Admin device approval hands over root key
        let dir_ipad = tempfile::tempdir().unwrap();
        let ipad_fleet_dir = FleetDir::new(dir_ipad.path());
        let ipad_id = Identity::generate().unwrap();
        let root_clone = RootKey::from_pkcs8(root.pkcs8()).unwrap();
        let code_b = code.clone();
        let dir_b = mgr_fleet_dir.clone();
        let own_b = mgr_id.fingerprint();
        let server = tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            let attempts = Mutex::new(Attempts::new());
            let res = accept_invite(
                &session.conn,
                &dir_b,
                own_b,
                session.peer,
                &code_b,
                &attempts,
                None,
                11,
                |_| async move {
                    InviteDecision::Approve(
                        Box::new(root_clone),
                        Choices {
                            no_admin: false,
                            ..Choices::default()
                        },
                    )
                },
            )
            .await
            .unwrap();
            (listener, res)
        });
        let client = connect(addr, &ipad_id, ServerTrust::FirstUse)
            .await
            .unwrap();
        let offer = Offer {
            label: None,
            name: "my-ipad".into(),
            host_at: None,
            viewer: None,
            vouch: None,
        };
        let (_fleet, got_root) = join_via_invite(
            &client.conn,
            &ipad_fleet_dir,
            ipad_id.fingerprint(),
            client.peer,
            &offer,
            &code,
            || {},
        )
        .await
        .unwrap();
        assert!(got_root.is_some());
        let (listener, heard) = server.await.unwrap();
        assert!(matches!(heard, InviteHeard::Added(a) if a.name == "my-ipad" && a.admin));

        // 3. Admin device decline refuses cleanly without touching fleet
        let dir_dec = tempfile::tempdir().unwrap();
        let dec_fleet_dir = FleetDir::new(dir_dec.path());
        let dec_id = Identity::generate().unwrap();
        let code_c = code.clone();
        let dir_c = mgr_fleet_dir.clone();
        let own_c = mgr_id.fingerprint();
        let server = tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            let attempts = Mutex::new(Attempts::new());
            let res = accept_invite(
                &session.conn,
                &dir_c,
                own_c,
                session.peer,
                &code_c,
                &attempts,
                None,
                12,
                |_| async move { InviteDecision::Decline },
            )
            .await
            .unwrap();
            (listener, res)
        });
        let client = connect(addr, &dec_id, ServerTrust::FirstUse).await.unwrap();
        let offer = Offer {
            label: None,
            name: "stranger".into(),
            host_at: None,
            viewer: None,
            vouch: None,
        };
        let res = join_via_invite(
            &client.conn,
            &dec_fleet_dir,
            dec_id.fingerprint(),
            client.peer,
            &offer,
            &code,
            || {},
        )
        .await;
        // Declined says so by its reason, which the joining app words.
        assert!(matches!(
            res,
            Err(NetError::JoinRefused(JoinRefusal::Declined, _))
        ));
        let (listener, heard) = server.await.unwrap();
        assert!(matches!(heard, InviteHeard::Declined));

        // 4. Wrong secret is rejected and counts against attempts
        let dir_bad = tempfile::tempdir().unwrap();
        let bad_fleet_dir = FleetDir::new(dir_bad.path());
        let bad_id = Identity::generate().unwrap();
        let code_d = code.clone();
        let dir_d = mgr_fleet_dir.clone();
        let own_d = mgr_id.fingerprint();
        let server = tokio::spawn(async move {
            let session = listener.accept().await.unwrap().unwrap();
            let attempts = Mutex::new(Attempts::new());
            accept_invite(
                &session.conn,
                &dir_d,
                own_d,
                session.peer,
                &code_d,
                &attempts,
                None,
                13,
                |_| async move { panic!("must never prompt approval on wrong code") },
            )
            .await
            .unwrap()
        });
        let client = connect(addr, &bad_id, ServerTrust::FirstUse).await.unwrap();
        let offer = Offer {
            label: None,
            name: "bad".into(),
            host_at: None,
            viewer: None,
            vouch: None,
        };
        assert!(matches!(
            join_via_invite(
                &client.conn,
                &bad_fleet_dir,
                bad_id.fingerprint(),
                client.peer,
                &offer,
                &wrong,
                || {},
            )
            .await,
            Err(NetError::JoinRefused(JoinRefusal::WrongCode, _))
        ));
        let heard = server.await.unwrap();
        assert!(matches!(heard, InviteHeard::WrongCode(left) if left < pairing::ATTEMPTS));
    }
}
