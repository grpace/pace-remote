//! Device identity: a P-256 key generated on the device. Peers are
//! recognized by the SHA-256 of the key's SubjectPublicKeyInfo, never by a
//! certificate chain or a name.

use crate::keystore::{self, Kept, KeyError, KeyUse, Opened, Signer};
use rustls_pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use std::{fmt, io, path::Path, str::FromStr, sync::Arc};

/// Why a device key could not be made, read or kept.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("cannot read or write the device key at {path}: {source}")]
    Io { path: String, source: io::Error },
    #[error("the device key file isn't a valid key: {0}")]
    BadKey(#[from] rcgen::Error),
    #[error(transparent)]
    Key(#[from] KeyError),
    #[error("the device key didn't sign: {0}")]
    Signing(String),
    #[error("not a certificate: {0}")]
    BadCertificate(String),
    #[error("a fingerprint looks like sha256:<64 hex digits>")]
    BadFingerprint,
}

/// SHA-256 of a public key. What gets pinned, authorized and logged.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// Fingerprint of the public key inside an X.509 certificate.
    pub fn of_certificate(cert: &CertificateDer<'_>) -> Result<Self, IdentityError> {
        Ok(Self(Sha256::digest(certificate_spki(cert)?).into()))
    }
}

/// The SubjectPublicKeyInfo of a certificate, DER, header and all.
///
/// `x509-parser` reads a key from the front of the structure and passes
/// over anything left inside it, and then hands back only what it read,
/// while TLS checks the handshake signature against the whole structure.
/// So the bytes are taken only when they are the whole of it, written the
/// one way DER allows: what is pinned is then what the handshake proved.
fn certificate_spki(cert: &CertificateDer<'_>) -> Result<Vec<u8>, IdentityError> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref())
        .map_err(|e| IdentityError::BadCertificate(e.to_string()))?;
    let raw = parsed.public_key().raw;
    if !whole_der_sequence(raw) {
        return Err(IdentityError::BadCertificate(
            "its public key isn't one whole structure".into(),
        ));
    }
    Ok(raw.to_vec())
}

/// Whether `der` is exactly one SEQUENCE: its length, written the shortest
/// way, covers every byte after the header and nothing more.
fn whole_der_sequence(der: &[u8]) -> bool {
    let [0x30, first, rest @ ..] = der else {
        return false;
    };
    let (length, content) = match (*first, rest) {
        (n @ 0..=0x7f, content) => (usize::from(n), content),
        (0x81, [n, content @ ..]) if *n >= 0x80 => (usize::from(*n), content),
        (0x82, [a, b, content @ ..]) if *a != 0 => {
            (usize::from(*a) << 8 | usize::from(*b), content)
        }
        _ => return false,
    };
    content.len() == length
}

impl Fingerprint {
    /// The 32 bytes of the hash.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The fingerprint with these bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

// Written as text (`sha256:...`) wherever it is stored or sent.
impl serde::Serialize for Fingerprint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Fingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", hex::encode(self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Fingerprint {
    type Err = IdentityError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let hex_part = s
            .trim()
            .strip_prefix("sha256:")
            .ok_or(IdentityError::BadFingerprint)?;
        let mut out = [0u8; 32];
        hex::decode_to_slice(hex_part, &mut out).map_err(|_| IdentityError::BadFingerprint)?;
        Ok(Self(out))
    }
}

/// DER of a P-256 SubjectPublicKeyInfo up to the 65-byte point: the
/// algorithm (id-ecPublicKey, prime256v1) and the BIT STRING header. The
/// only kind of device key there is.
pub(crate) const P256_SPKI_PREFIX: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

/// Another device's public key, as a SubjectPublicKeyInfo: for checking a
/// signature by a device the roster names only by fingerprint (which is
/// the hash of these very bytes, so holding the key and holding the
/// fingerprint that matches it are the same thing).
#[derive(Clone, PartialEq, Eq)]
pub struct DevicePublic {
    spki: Vec<u8>,
    point: Vec<u8>,
    fingerprint: Fingerprint,
}

impl DevicePublic {
    /// The key for a SubjectPublicKeyInfo, DER. `None` unless it is a
    /// P-256 key.
    pub fn from_spki(spki: Vec<u8>) -> Option<Self> {
        let point = spki.strip_prefix(&P256_SPKI_PREFIX[..])?;
        if point.len() != 65 || point[0] != 4 {
            return None;
        }
        Some(Self {
            fingerprint: Fingerprint::from_bytes(Sha256::digest(&spki).into()),
            point: point.to_vec(),
            spki,
        })
    }

    /// The key a peer showed in TLS.
    pub fn of_certificate(cert: &CertificateDer<'_>) -> Option<Self> {
        Self::from_spki(certificate_spki(cert).ok()?)
    }

    /// Reads a fingerprint from its base64.
    pub fn from_base64(text: &str) -> Option<Self> {
        use base64::{Engine, engine::general_purpose::STANDARD};
        Self::from_spki(STANDARD.decode(text.trim()).ok()?)
    }

    /// The fingerprint's base64.
    pub fn to_base64(&self) -> String {
        use base64::{Engine, engine::general_purpose::STANDARD};
        STANDARD.encode(&self.spki)
    }

    /// What the roster calls this key.
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    /// The whole SubjectPublicKeyInfo, DER.
    pub fn spki(&self) -> &[u8] {
        &self.spki
    }

    /// Whether `signature` is this key's, over `context` followed by
    /// `body`, as [`Identity::sign`] makes it.
    pub fn verify(&self, context: &[u8], body: &[u8], signature: &[u8]) -> bool {
        use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &self.point)
            .verify(&message, signature)
            .is_ok()
    }
}

impl fmt::Debug for DevicePublic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DevicePublic({})", self.fingerprint)
    }
}

/// This device's key and the self-signed certificate that carries it in TLS.
///
/// The key itself may be somewhere this program cannot read (a TPM, the
/// Secure Enclave, Windows' key store): what is held here is the means to
/// sign with it ([`crate::keystore`]). Cloning shares that; it copies no
/// key.
#[derive(Clone)]
pub struct Identity {
    signer: Arc<dyn Signer>,
    /// The key itself, when its holder may read it.
    pkcs8: Option<Arc<Vec<u8>>>,
    /// The SubjectPublicKeyInfo, DER: what the fingerprint hashes.
    spki: Vec<u8>,
    point: [u8; 65],
    cert: CertificateDer<'static>,
    fingerprint: Fingerprint,
    kept: Kept,
}

/// A key as rcgen needs it to sign a certificate: wherever it is kept.
struct CertificateKey<'a> {
    signer: &'a dyn Signer,
    point: &'a [u8; 65],
}

impl rcgen::PublicKeyData for CertificateKey<'_> {
    fn der_bytes(&self) -> &[u8] {
        self.point
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

impl rcgen::SigningKey for CertificateKey<'_> {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        self.signer
            .sign(message)
            .map(|signature| der_signature(&signature))
            .map_err(|_| rcgen::Error::RemoteKeyError)
    }
}

/// An ECDSA signature given as r and s, as the DER X.509 and TLS carry:
/// a sequence of two integers.
pub fn der_signature(fixed: &[u8; 64]) -> Vec<u8> {
    fn integer(out: &mut Vec<u8>, bytes: &[u8]) {
        let bytes = &bytes[bytes
            .iter()
            .take_while(|b| **b == 0)
            .count()
            .min(bytes.len() - 1)..];
        let pad = bytes[0] & 0x80 != 0;
        out.push(0x02);
        out.push(bytes.len() as u8 + u8::from(pad));
        if pad {
            out.push(0);
        }
        out.extend_from_slice(bytes);
    }
    let mut body = Vec::with_capacity(70);
    integer(&mut body, &fixed[..32]);
    integer(&mut body, &fixed[32..]);
    let mut out = vec![0x30, body.len() as u8];
    out.extend_from_slice(&body);
    out
}

/// The other way: r and s out of a DER signature, as a store that signs
/// in DER gives it (the Secure Enclave). `None` unless it is a P-256
/// signature and nothing more.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "ios", test)),
    allow(dead_code)
)]
pub(crate) fn fixed_signature(der: &[u8]) -> Option<[u8; 64]> {
    fn integer<'a>(der: &'a [u8], out: &mut [u8]) -> Option<&'a [u8]> {
        let (&[0x02, len], rest) = der.split_first_chunk::<2>()? else {
            return None;
        };
        let (value, rest) = rest.split_at_checked(len as usize)?;
        let value = match value {
            [0, tail @ ..] => tail,
            value => value,
        };
        let at = out.len().checked_sub(value.len())?;
        out[at..].copy_from_slice(value);
        Some(rest)
    }
    let (&[0x30, len], body) = der.split_first_chunk::<2>()? else {
        return None;
    };
    if body.len() != len as usize {
        return None;
    }
    let mut fixed = [0u8; 64];
    let (r, s) = fixed.split_at_mut(32);
    let rest = integer(body, r)?;
    integer(rest, s)?.is_empty().then_some(fixed)
}

/// The key as rustls needs it for a handshake: it signs wherever the key
/// is kept.
struct TlsKey(Arc<dyn Signer>);

impl fmt::Debug for TlsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TlsKey")
    }
}

impl rustls::sign::SigningKey for TlsKey {
    fn choose_scheme(
        &self,
        offered: &[rustls::SignatureScheme],
    ) -> Option<Box<dyn rustls::sign::Signer>> {
        offered
            .contains(&rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
            .then(|| Box::new(Self(self.0.clone())) as Box<dyn rustls::sign::Signer>)
    }

    fn algorithm(&self) -> rustls::SignatureAlgorithm {
        rustls::SignatureAlgorithm::ECDSA
    }
}

impl rustls::sign::Signer for TlsKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        self.0
            .sign(message)
            .map(|signature| der_signature(&signature))
            .map_err(|e| rustls::Error::General(format!("the device key didn't sign: {e}")))
    }

    fn scheme(&self) -> rustls::SignatureScheme {
        rustls::SignatureScheme::ECDSA_NISTP256_SHA256
    }
}

impl Identity {
    /// A key for this run only, kept nowhere.
    pub fn generate() -> Result<Self, IdentityError> {
        Self::from_opened(Opened::in_memory(keystore::generate_pkcs8())?, None)
    }

    /// The key of a device that views, at `path`, made on first use.
    ///
    /// `path` is where the key's file was before keys went to the
    /// system's stores (`device-key.pem`), and still is where no store
    /// takes it; beside it is the note of where the key is kept
    /// ([`crate::keystore`]). The file is readable by its owner only
    /// (mode 600 on Unix; an access list naming only the current user on
    /// Windows).
    pub fn load_or_create(path: &Path) -> Result<Self, IdentityError> {
        Self::load_or_create_for(path, KeyUse::Device)
    }

    /// The key at `path` for `use_`, made on first use: what the key is
    /// for decides how it may be kept.
    pub fn load_or_create_for(path: &Path, use_: KeyUse) -> Result<Self, IdentityError> {
        Self::from_opened(keystore::load_or_create(path, use_)?, Some(path))
    }

    /// The key at `path`, if there is one.
    pub fn load_for(path: &Path, use_: KeyUse) -> Result<Option<Self>, IdentityError> {
        keystore::load(path, use_)?
            .map(|opened| Self::from_opened(opened, Some(path)))
            .transpose()
    }

    /// The fingerprint of the key at `path`, without opening the store it
    /// is kept in: nothing is asked of a TPM, a keyring or a person.
    pub fn fingerprint_at(path: &Path) -> Option<Fingerprint> {
        let point = keystore::public_at(path)?;
        let mut hash = Sha256::new();
        hash.update(P256_SPKI_PREFIX);
        hash.update(point);
        Some(Fingerprint(hash.finalize().into()))
    }

    /// Whether a key is kept at `path`.
    pub fn exists(path: &Path) -> bool {
        keystore::exists(path)
    }

    /// The identity for a key given as PEM, as a key file holds it: for
    /// a process that is handed the key over a pipe rather than reading
    /// it (the Windows service's SSH helper). Kept nowhere.
    pub fn from_pem(pem: &str) -> Result<Self, IdentityError> {
        let der = keystore::der_of(pem).map_err(|reason| KeyError::Bad {
            path: "the key given".to_owned(),
            reason,
        })?;
        Self::from_opened(Opened::in_memory(der)?, None)
    }

    /// The identity for a key systemd opened for this service from a
    /// credential the TPM sealed. Kept where it came from: this process
    /// never writes it.
    pub fn from_tpm_credential(pem: &str) -> Result<Self, IdentityError> {
        let der = keystore::der_of(pem).map_err(|reason| KeyError::Bad {
            path: "the credential".to_owned(),
            reason,
        })?;
        Self::from_opened(Opened::sealed_by_tpm(der)?, None)
    }

    /// The private key as PEM, as a key file holds it, when its holder
    /// may read it: a host's key, which moves between the computer's
    /// accounts. `None` for a key held in hardware. Never logged.
    pub fn private_pem(&self) -> Option<String> {
        self.pkcs8.as_deref().map(|der| keystore::pem_of(der))
    }

    fn from_opened(opened: Opened, path: Option<&Path>) -> Result<Self, IdentityError> {
        let mut spki = P256_SPKI_PREFIX.to_vec();
        spki.extend_from_slice(&opened.point);
        // A held key's certificate is kept beside it, so that starting a
        // program asks the hardware for no signature.
        let kept_cert = opened.certificate.as_ref().and_then(|der| {
            let cert = CertificateDer::from(der.clone());
            let (_, parsed) = x509_parser::parse_x509_certificate(cert.as_ref()).ok()?;
            (parsed.public_key().raw == spki).then_some(cert)
        });
        let cert = match kept_cert {
            Some(cert) => cert,
            None => {
                // The certificate is only a container for the public key:
                // peers pin the key, so its name and validity dates carry
                // no meaning.
                let params = rcgen::CertificateParams::new(vec!["paceremote".to_owned()])?;
                let cert = params
                    .self_signed(&CertificateKey {
                        signer: opened.signer.as_ref(),
                        point: &opened.point,
                    })?
                    .der()
                    .clone();
                if let Some(path) = path {
                    keystore::keep_certificate(path, cert.as_ref());
                }
                cert
            }
        };
        Ok(Self {
            fingerprint: Fingerprint(Sha256::digest(&spki).into()),
            spki,
            point: opened.point,
            signer: opened.signer,
            pkcs8: opened.pkcs8,
            cert,
            kept: opened.kept,
        })
    }

    /// Its key's fingerprint.
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    /// Where the key is kept, and why not somewhere better.
    pub fn kept(&self) -> &Kept {
        &self.kept
    }

    /// The public key as a SubjectPublicKeyInfo, DER.
    pub fn public_key_info(&self) -> &[u8] {
        &self.spki
    }

    /// The public key as an uncompressed point.
    pub fn point(&self) -> &[u8; 65] {
        &self.point
    }

    /// This device's own public half, for checking a signature it made.
    pub fn public(&self) -> DevicePublic {
        DevicePublic::from_spki(self.spki.clone()).expect("a device key is a P-256 key")
    }

    /// Signs `context` followed by `body` with this device's key: ECDSA
    /// P-256 with SHA-256, as r and s of 32 bytes each.
    pub fn sign(&self, context: &[u8], body: &[u8]) -> Result<Vec<u8>, IdentityError> {
        let mut message = context.to_vec();
        message.extend_from_slice(body);
        self.sign_message(&message).map(|s| s.to_vec())
    }

    /// Signs `message` as it is, for the other protocols that prove this
    /// same key (SSH): r and s of 32 bytes each.
    pub fn sign_message(&self, message: &[u8]) -> Result<[u8; 64], IdentityError> {
        self.signer.sign(message).map_err(IdentityError::Signing)
    }

    /// The private key as PKCS#8 DER, when its holder may read it (a
    /// host's key, a key in a file): for what must hold the key itself,
    /// like an SSH server's host key. `None` for a key held in hardware.
    /// Never log or store it.
    pub fn pkcs8_der(&self) -> Option<&[u8]> {
        self.pkcs8.as_deref().map(Vec::as_slice)
    }

    pub(crate) fn certificate(&self) -> CertificateDer<'static> {
        self.cert.clone()
    }

    /// The key and its certificate as a TLS handshake uses them.
    pub(crate) fn certified(&self) -> Arc<rustls::sign::CertifiedKey> {
        Arc::new(rustls::sign::CertifiedKey::new(
            vec![self.certificate()],
            Arc::new(TlsKey(self.signer.clone())),
        ))
    }
}

/// Writes a new file only its owner can read or change: mode 600 on Unix,
/// an access list naming only the user on Windows. Fails if it exists.
#[cfg(unix)]
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

#[cfg(windows)]
pub use crate::winacl::write_private;

#[cfg(not(any(unix, windows)))]
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_key_keeps_its_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys/device.pem");
        let first = Identity::load_or_create(&path).unwrap();
        let second = Identity::load_or_create(&path).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_ne!(
            first.fingerprint(),
            Identity::generate().unwrap().fingerprint()
        );
    }

    #[test]
    fn fingerprints_round_trip_as_text() {
        let fp = Identity::generate().unwrap().fingerprint();
        assert_eq!(fp.to_string().parse::<Fingerprint>().unwrap(), fp);
        assert!("sha256:abc".parse::<Fingerprint>().is_err());
        assert!("md5:00".parse::<Fingerprint>().is_err());
    }
}
