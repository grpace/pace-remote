//! Device keys as SSH sees them.
//!
//! A device key is a P-256 key, which SSH calls `ecdsa-sha2-nistp256`, so
//! the same key that proves a device to the stream proves it to SSH. The
//! roster names keys by the SHA-256 of their SubjectPublicKeyInfo; this
//! module turns an SSH public key into that fingerprint, and decides which
//! keys are admitted and trusted.

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use pace_network::{Fingerprint, Identity, fleet::Roster};
use ring::rand::SystemRandom;
use sha2::{Digest, Sha256};

/// SSH's name for a P-256 key.
pub const KEY_TYPE: &str = "ecdsa-sha2-nistp256";
const CURVE: &str = "nistp256";

/// DER of a P-256 SubjectPublicKeyInfo up to the point: the algorithm
/// (id-ecPublicKey, prime256v1) and the BIT STRING header.
const SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// The fingerprint the roster uses for a P-256 public key given as an
/// uncompressed point (65 bytes, starting with 4). `None` for anything else.
pub fn fingerprint_of_point(point: &[u8]) -> Option<Fingerprint> {
    if point.len() != 65 || point[0] != 4 {
        return None;
    }
    let mut h = Sha256::new();
    h.update(SPKI_PREFIX);
    h.update(point);
    Some(Fingerprint::from_bytes(h.finalize().into()))
}

/// The fingerprint of an SSH public key blob (the wire encoding, as in
/// `authorized_keys` after base64). `None` unless it is a P-256 key.
pub fn fingerprint_of_blob(blob: &[u8]) -> Option<Fingerprint> {
    let mut r = Reader(blob);
    if r.string()? != KEY_TYPE.as_bytes() || r.string()? != CURVE.as_bytes() {
        return None;
    }
    let point = r.string()?;
    if !r.0.is_empty() {
        return None;
    }
    fingerprint_of_point(point)
}

/// Why a client key is not let in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The key is not a device key at all (not P-256).
    NotADeviceKey,
    /// This host has no fleet, so no roster says who may log in.
    NoFleet,
    /// The roster removed it.
    Removed(Fingerprint),
    /// The roster does not list it as a device that views.
    NotListed(Fingerprint),
    /// The roster lists it as a host-only computer's.
    HostOnly(Fingerprint),
    /// This host itself was removed from the fleet: it shares nothing,
    /// so it admits nobody, and its open logins end with it.
    HostRemoved,
}

/// Decides whether the client key `point` may log in: the same rule the
/// stream uses. A key the roster lists as a viewing device is admitted; a
/// removed key, an unlisted key, and every key on a host with no fleet,
/// or on a host the fleet itself removed (`own`), are not.
pub fn admit(
    roster: Option<&Roster>,
    own: &Fingerprint,
    point: &[u8],
) -> Result<Fingerprint, Refusal> {
    let fp = fingerprint_of_point(point).ok_or(Refusal::NotADeviceKey)?;
    let roster = roster.ok_or(Refusal::NoFleet)?;
    // A computer the fleet removed serves nothing: not a shell, not
    // files, not a kept shell. Only a device proving the fleet's recovery
    // code is still answered, and that is the stream's own purpose, not
    // a login.
    if !roster.trusts_host(own) {
        return Err(Refusal::HostRemoved);
    }
    if roster.is_removed(&fp) {
        Err(Refusal::Removed(fp))
    } else if roster.admits_viewer(&fp) {
        Ok(fp)
    } else if roster.holds_back(&fp) {
        Err(Refusal::HostOnly(fp))
    } else {
        Err(Refusal::NotListed(fp))
    }
}

/// Decides whether a host key an SSH client was shown belongs to the
/// roster's host `name`. `key_type` and `key_base64` are as OpenSSH passes
/// them to a `KnownHostsCommand` (`%t`, `%K`).
pub fn host_key_trusted(
    roster: &Roster,
    name: &str,
    key_type: &str,
    key_base64: &str,
) -> Result<(), String> {
    let member = roster
        .member(name)
        .ok_or_else(|| format!("no device called {name} is in your fleet"))?;
    let expected = member
        .host
        .ok_or_else(|| format!("{name} is in your fleet as a viewing device, not a computer"))?;
    if key_type != KEY_TYPE {
        return Err(format!(
            "{name} offered a {key_type} host key; fleet hosts use their device key ({KEY_TYPE})"
        ));
    }
    let shown = B64
        .decode(key_base64.trim())
        .ok()
        .and_then(|blob| fingerprint_of_blob(&blob))
        .ok_or_else(|| format!("{name} offered a computer key that isn't a P-256 key"))?;
    if shown != expected || !roster.trusts_host(&shown) {
        return Err(format!(
            "the device answering as {name} shows key {shown}, but your fleet's list gives {name} \
             the key {expected}. Refusing to connect"
        ));
    }
    Ok(())
}

/// A device key, able to sign as SSH expects. It signs wherever the key
/// is kept (`pace_network::keystore`): a key in a TPM or the Secure Enclave
/// logs in without ever being read.
pub struct DeviceKey {
    identity: Identity,
}

impl DeviceKey {
    /// The SSH key of this device's identity. Nothing is copied out of
    /// where the key is kept.
    pub fn of(identity: &Identity) -> Self {
        Self {
            identity: identity.clone(),
        }
    }

    /// The uncompressed public point.
    pub fn point(&self) -> &[u8] {
        self.identity.point()
    }

    /// The key's fingerprint, the same one the fleet's roster lists.
    pub fn fingerprint(&self) -> Fingerprint {
        self.identity.fingerprint()
    }

    /// The public key in SSH's wire encoding.
    pub fn public_blob(&self) -> Vec<u8> {
        blob_of_point(self.point())
    }

    /// An SSH signature over `data`: the key type, then r and s as mpints.
    pub fn sign(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        let sig = self
            .identity
            .sign_message(data)
            .map_err(|e| e.to_string())?;
        let (r, s) = sig.split_at(32);
        let mut inner = Vec::with_capacity(74);
        put_mpint(&mut inner, r);
        put_mpint(&mut inner, s);
        let mut out = Vec::with_capacity(100);
        put_string(&mut out, KEY_TYPE.as_bytes());
        put_string(&mut out, &inner);
        Ok(out)
    }
}

/// What follows a host's fleet name in the name `ssh` knows it by
/// (`pace ssh --setup` writes it as the `HostKeyAlias`), which a host's
/// certificate must be made out to.
pub const HOST_ALIAS_SUFFIX: &str = ".paceremote";

/// SSH's name for a certificate over a P-256 key.
pub const CERT_TYPE: &str = "ecdsa-sha2-nistp256-cert-v01@openssh.com";
/// A host certificate, as against a user's.
const CERT_HOST: u32 = 2;

/// How long before now a host certificate is made to start. A service
/// starts with the computer, often before its clock is set: a clock that
/// was hours ahead and is then corrected must not leave the certificate
/// not valid yet. Nothing is lost by it, since a certificate is trusted for
/// the key that signed it.
pub const CERTIFICATE_BACKDATE: u64 = 2 * 24 * 3600;

/// Signs an SSH host certificate with a host's device key: the statement
/// that the key `subject` (an uncompressed P-256 point) serves that host's
/// shells until `valid_before` (seconds since 1970), under the names
/// `principals`.
///
/// It exists for a host whose device key is held by a system service
/// that runs no shell: the shells run as the computer's owner, in a
/// process that must not hold the device key, so that process has a key
/// of its own and this certificate to show for it. A device trusts it
/// exactly as far as it trusts the device key that signed it
/// ([`host_certificate_trusted`]), and for a few days at a time.
pub fn sign_host_certificate(
    host: &DeviceKey,
    subject: &[u8],
    principals: &[&str],
    valid_after: u64,
    valid_before: u64,
) -> Result<Vec<u8>, String> {
    if fingerprint_of_point(subject).is_none() {
        return Err("a certificate is for a P-256 key".to_owned());
    }
    let mut nonce = [0u8; 32];
    ring::rand::SecureRandom::fill(&SystemRandom::new(), &mut nonce)
        .map_err(|_| "the system gave no random bytes".to_owned())?;
    let mut names = Vec::new();
    for name in principals {
        put_string(&mut names, name.as_bytes());
    }
    let mut cert = Vec::with_capacity(512);
    put_string(&mut cert, CERT_TYPE.as_bytes());
    put_string(&mut cert, &nonce);
    put_string(&mut cert, CURVE.as_bytes());
    put_string(&mut cert, subject);
    cert.extend_from_slice(&0u64.to_be_bytes()); // serial
    cert.extend_from_slice(&CERT_HOST.to_be_bytes());
    put_string(&mut cert, b"pace-remote shells");
    put_string(&mut cert, &names);
    cert.extend_from_slice(&valid_after.to_be_bytes());
    cert.extend_from_slice(&valid_before.to_be_bytes());
    put_string(&mut cert, b""); // critical options
    put_string(&mut cert, b""); // extensions
    put_string(&mut cert, b""); // reserved
    put_string(&mut cert, &host.public_blob());
    let signature = host.sign(&cert)?;
    put_string(&mut cert, &signature);
    Ok(cert)
}

/// The P-256 point a host certificate is for, without judging it.
pub fn certificate_subject(cert: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader(cert);
    if r.string()? != CERT_TYPE.as_bytes() {
        return None;
    }
    r.string()?;
    if r.string()? != CURVE.as_bytes() {
        return None;
    }
    Some(r.string()?.to_vec())
}

/// The key that signed a host certificate, in SSH's wire encoding,
/// without judging it.
pub fn certificate_signer(cert: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader(cert);
    // Type, nonce, curve, point.
    for _ in 0..4 {
        r.string()?;
    }
    // Serial (two words), type, key id, principals, the validity (four
    // words), critical options, extensions, reserved.
    r.u32()?;
    r.u32()?;
    r.u32()?;
    r.string()?;
    r.string()?;
    for _ in 0..4 {
        r.u32()?;
    }
    for _ in 0..3 {
        r.string()?;
    }
    Some(r.string()?.to_vec())
}

/// Decides whether a host certificate an SSH client was shown speaks for
/// the roster's host `name` at time `now` (seconds since 1970): signed by
/// the device key the roster gives that host, a host certificate, in its
/// validity, naming that host, and asking for nothing this reader does
/// not know.
pub fn host_certificate_trusted(
    roster: &Roster,
    name: &str,
    cert: &[u8],
    now: u64,
) -> Result<(), String> {
    let member = roster
        .member(name)
        .ok_or_else(|| format!("no device called {name} is in your fleet"))?;
    let expected = member
        .host
        .ok_or_else(|| format!("{name} is in your fleet as a viewing device, not a computer"))?;
    let malformed = || format!("{name} offered a certificate that can't be read");
    let mut r = Reader(cert);
    let u64_of =
        |r: &mut Reader| -> Option<u64> { Some(((r.u32()? as u64) << 32) | r.u32()? as u64) };
    if r.string().ok_or_else(malformed)? != CERT_TYPE.as_bytes() {
        return Err(format!(
            "{name} offered a certificate that isn't over a device key ({CERT_TYPE})"
        ));
    }
    r.string().ok_or_else(malformed)?; // nonce
    let curve = r.string().ok_or_else(malformed)?;
    let subject = r.string().ok_or_else(malformed)?;
    if curve != CURVE.as_bytes() || fingerprint_of_point(subject).is_none() {
        return Err(malformed());
    }
    u64_of(&mut r).ok_or_else(malformed)?; // serial
    let kind = r.u32().ok_or_else(malformed)?;
    r.string().ok_or_else(malformed)?; // key id
    let mut principals = Reader(r.string().ok_or_else(malformed)?);
    let valid_after = u64_of(&mut r).ok_or_else(malformed)?;
    let valid_before = u64_of(&mut r).ok_or_else(malformed)?;
    let critical = r.string().ok_or_else(malformed)?;
    r.string().ok_or_else(malformed)?; // extensions
    r.string().ok_or_else(malformed)?; // reserved
    let signer = r.string().ok_or_else(malformed)?;
    // Everything before the signature is what was signed.
    let signed = &cert[..cert.len() - r.0.len()];
    let signature = r.string().ok_or_else(malformed)?;
    if !r.0.is_empty() {
        return Err(malformed());
    }
    let signer_key = fingerprint_of_blob(signer).ok_or_else(malformed)?;
    if signer_key != expected || !roster.trusts_host(&signer_key) {
        return Err(format!(
            "the device answering as {name} shows a certificate signed by key {signer_key}, but \
             your fleet's list gives {name} the key {expected}. Refusing to connect"
        ));
    }
    if kind != CERT_HOST {
        return Err(format!(
            "{name} offered a certificate that isn't a computer's"
        ));
    }
    if !critical.is_empty() {
        return Err(format!(
            "{name} offered a certificate with conditions this program doesn't know"
        ));
    }
    if now < valid_after || now >= valid_before {
        return Err(format!(
            "{name} offered a certificate that isn't valid now: it renews it every few days while \
             it runs, so this computer's or that one's clock is wrong, or the certificate is an \
             old one"
        ));
    }
    let mut named = false;
    while !principals.0.is_empty() {
        let principal = principals.string().ok_or_else(malformed)?;
        named |= principal.eq_ignore_ascii_case(member.name.as_bytes());
    }
    if !named {
        return Err(format!(
            "{name} offered a certificate made out to another name"
        ));
    }
    // The signature: the key type, then r and s as mpints, over `signed`.
    let mut sig = Reader(signature);
    if sig.string().ok_or_else(malformed)? != KEY_TYPE.as_bytes() {
        return Err(malformed());
    }
    let mut rs = Reader(sig.string().ok_or_else(malformed)?);
    let mut fixed = [0u8; 64];
    for half in fixed.as_chunks_mut::<32>().0 {
        let n = rs.string().ok_or_else(malformed)?;
        let n = &n[n.iter().take_while(|b| **b == 0).count()..];
        if n.len() > 32 {
            return Err(malformed());
        }
        half[32 - n.len()..].copy_from_slice(n);
    }
    let mut signer_reader = Reader(signer);
    signer_reader.string();
    signer_reader.string();
    let point = signer_reader.string().ok_or_else(malformed)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED, point)
        .verify(signed, &fixed)
        .map_err(|_| {
            format!(
                "{name} offered a certificate whose signature doesn't check out. Refusing to \
                 connect"
            )
        })
}

/// A P-256 public point as one `authorized_keys`/`.pub` line: for a key
/// whose public half is known without opening the store it is kept in.
pub fn openssh_public(point: &[u8], comment: &str) -> String {
    format!("{KEY_TYPE} {} {comment}", B64.encode(blob_of_point(point)))
}

/// A P-256 public point in SSH's wire encoding.
pub fn blob_of_point(point: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(104);
    put_string(&mut out, KEY_TYPE.as_bytes());
    put_string(&mut out, CURVE.as_bytes());
    put_string(&mut out, point);
    out
}

pub(crate) fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    out.extend_from_slice(&(s.len() as u32).to_be_bytes());
    out.extend_from_slice(s);
}

/// A non-negative big-endian integer as an SSH mpint.
fn put_mpint(out: &mut Vec<u8>, n: &[u8]) {
    let n = &n[n.iter().take_while(|b| **b == 0).count()..];
    let pad = n.first().is_some_and(|b| b & 0x80 != 0);
    out.extend_from_slice(&((n.len() + pad as usize) as u32).to_be_bytes());
    if pad {
        out.push(0);
    }
    out.extend_from_slice(n);
}

/// Reads SSH wire types from a byte slice.
pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    pub(crate) fn u32(&mut self) -> Option<u32> {
        let (head, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_be_bytes(*head))
    }

    pub(crate) fn string(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        if self.0.len() < len {
            return None;
        }
        let (s, rest) = self.0.split_at(len);
        self.0 = rest;
        Some(s)
    }

    pub(crate) fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::fleet::Role;

    fn device() -> (Identity, DeviceKey) {
        let identity = Identity::generate().unwrap();
        let key = DeviceKey::of(&identity);
        (identity, key)
    }

    #[test]
    fn ssh_sees_the_same_fingerprint_as_the_roster() {
        let (identity, key) = device();
        assert_eq!(key.fingerprint(), identity.fingerprint());
        assert_eq!(
            fingerprint_of_blob(&key.public_blob()),
            Some(identity.fingerprint())
        );
    }

    /// A key that serves a host's shells is trusted only with a
    /// certificate the roster's key for that host signed, for that host,
    /// in its validity, unaltered.
    #[test]
    fn a_shell_key_is_trusted_only_with_its_hosts_certificate() {
        let (host_id, host) = device();
        let (_, shell) = device();
        let (_, impostor) = device();
        let mut roster = Roster::new();
        roster
            .enroll("desk", Role::Host, host_id.fingerprint(), None, 0)
            .unwrap();
        let (_, other) = device();
        roster
            .enroll("den", Role::Host, other.fingerprint(), None, 0)
            .unwrap();
        let names = ["desk", "desk.paceremote"];
        let cert = sign_host_certificate(&host, shell.point(), &names, 100, 200).unwrap();
        assert_eq!(certificate_subject(&cert).as_deref(), Some(shell.point()));
        assert_eq!(certificate_signer(&cert), Some(host.public_blob()));
        assert!(host_certificate_trusted(&roster, "desk", &cert, 150).is_ok());
        assert!(host_certificate_trusted(&roster, "DESK", &cert, 150).is_ok());
        // Before and after its validity.
        assert!(host_certificate_trusted(&roster, "desk", &cert, 99).is_err());
        assert!(host_certificate_trusted(&roster, "desk", &cert, 200).is_err());
        // Shown for another host of the fleet.
        assert!(host_certificate_trusted(&roster, "den", &cert, 150).is_err());
        // Signed by a key the roster does not give this host.
        let forged = sign_host_certificate(&impostor, shell.point(), &names, 100, 200).unwrap();
        assert!(host_certificate_trusted(&roster, "desk", &forged, 150).is_err());
        // One host's key cannot vouch for a shell on another.
        let crossed = sign_host_certificate(&other, shell.point(), &names, 100, 200).unwrap();
        assert!(host_certificate_trusted(&roster, "desk", &crossed, 150).is_err());
        // Altered anywhere (here: the validity), the signature fails.
        for i in 0..cert.len() {
            let mut altered = cert.clone();
            altered[i] ^= 1;
            assert!(
                host_certificate_trusted(&roster, "desk", &altered, 150).is_err(),
                "byte {i}"
            );
        }
        // Cut short, or with something after it.
        assert!(host_certificate_trusted(&roster, "desk", &cert[..cert.len() - 1], 150).is_err());
        let mut longer = cert.clone();
        longer.push(0);
        assert!(host_certificate_trusted(&roster, "desk", &longer, 150).is_err());
        // The host removed from the fleet vouches for nothing.
        roster.remove("desk");
        assert!(host_certificate_trusted(&roster, "desk", &cert, 150).is_err());
    }

    #[test]
    fn only_listed_viewing_devices_may_log_in() {
        let (_, viewer) = device();
        let (_, stranger) = device();
        let (_, host) = device();
        let mut roster = Roster::new();
        roster
            .enroll("laptop", Role::Viewer, viewer.fingerprint(), None, 0)
            .unwrap();
        roster
            .enroll("desk", Role::Host, host.fingerprint(), None, 0)
            .unwrap();
        // This host is `desk`, whose own standing is judged too.
        let own = host.fingerprint();

        // In the roster: admitted.
        assert_eq!(
            admit(Some(&roster), &own, viewer.point()),
            Ok(viewer.fingerprint())
        );
        // Not in the roster: refused.
        assert_eq!(
            admit(Some(&roster), &own, stranger.point()),
            Err(Refusal::NotListed(stranger.fingerprint()))
        );
        // A host key is not a key to log in with.
        assert!(admit(Some(&roster), &own, host.point()).is_err());
        // No fleet: nobody.
        assert_eq!(admit(None, &own, viewer.point()), Err(Refusal::NoFleet));
        // Not a P-256 point.
        assert_eq!(
            admit(Some(&roster), &own, &[4; 33]),
            Err(Refusal::NotADeviceKey)
        );
        // This computer itself removed from the fleet: nobody logs in,
        // whatever key they show, and the open logins end with it.
        let mut gone = roster.clone();
        gone.remove("desk");
        assert_eq!(
            admit(Some(&gone), &own, viewer.point()),
            Err(Refusal::HostRemoved)
        );
        // Removed from the fleet: refused from the next roster on.
        roster.remove("laptop");
        assert_eq!(
            admit(Some(&roster), &own, viewer.point()),
            Err(Refusal::Removed(viewer.fingerprint()))
        );
    }

    #[test]
    fn only_the_rosters_host_key_is_trusted() {
        let (_, host) = device();
        let (_, impostor) = device();
        let mut roster = Roster::new();
        roster
            .enroll("desk", Role::Host, host.fingerprint(), None, 0)
            .unwrap();
        let b64 = |k: &DeviceKey| B64.encode(k.public_blob());

        assert!(host_key_trusted(&roster, "desk", KEY_TYPE, &b64(&host)).is_ok());
        assert!(host_key_trusted(&roster, "DESK", KEY_TYPE, &b64(&host)).is_ok());
        assert!(host_key_trusted(&roster, "desk", KEY_TYPE, &b64(&impostor)).is_err());
        assert!(host_key_trusted(&roster, "other", KEY_TYPE, &b64(&host)).is_err());
        assert!(host_key_trusted(&roster, "desk", "ssh-ed25519", &b64(&host)).is_err());
        roster.remove("desk");
        assert!(host_key_trusted(&roster, "desk", KEY_TYPE, &b64(&host)).is_err());
    }
}
