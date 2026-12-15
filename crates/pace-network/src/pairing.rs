//! Pairing a machine into a fleet with a short code ([`crate::join`]).
//!
//! The joining machine shows a code; the admin types it. The secret in it
//! is never sent. Both sides run SPAKE2 with it as the password and the two device
//! keys' fingerprints as the identities, so each side ends with a shared
//! key only if both used the same code, and someone who watches or even
//! takes part in an exchange learns nothing that lets them test other
//! codes offline: each try costs one connection. Each side then proves it
//! holds the shared key with a MAC over the TLS connection's exporter
//! value, which binds the proof to this one connection: a machine in the
//! middle runs two TLS connections with different exporters, and cannot
//! pass a proof from one on to the other.
//!
//! The joining machine allows [`ATTEMPTS`] wrong proofs per code, then stops.
//!
//! A machine that views as well as hosts has a second key. Its host may
//! name that key in its proof, with a signature by it over the same
//! exporter value ([`viewer_proof`]), so the admin admits both keys in one
//! pairing, and only a key the machine really holds.

use crate::identity::{Fingerprint, Identity as DeviceKey, IdentityError};
use pace_protocol::control::ViewerKey;
use ring::{
    hmac,
    signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey},
};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};

/// Wrong codes a host accepts before it gives the code up.
pub const ATTEMPTS: u32 = 3;

/// Label for the TLS exporter value the proofs are bound to.
pub const EXPORTER_LABEL: &[u8] = b"EXPORTER-paceremote-pair";

/// Why pairing with a join code failed.
#[derive(Debug, thiserror::Error)]
pub enum PairError {
    #[error("the pairing message was malformed")]
    BadMessage,
}

/// Which end of a pairing this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Admin,
    Joiner,
}

/// What a proof is made over before the exporter value, for each side: it
/// says what the proof is of, so one made in a joining can pass for
/// nothing else (a guest's invite has its own, `crate::guest`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Labels {
    /// Side A's: the client's.
    pub admin: &'static [u8],
    /// Side B's: the server's.
    pub joiner: &'static [u8],
}

/// The labels of a machine joining a fleet.
pub const JOIN_LABELS: Labels = Labels {
    admin: b"paceremote pair admin",
    joiner: b"paceremote pair host",
};

impl Side {
    fn label(self, labels: Labels) -> &'static [u8] {
        match self {
            Self::Admin => labels.admin,
            Self::Joiner => labels.joiner,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Admin => Self::Joiner,
            Self::Joiner => Self::Admin,
        }
    }
}

/// A pairing under way: the first SPAKE2 message is sent, the peer's is
/// awaited.
pub struct Pake {
    side: Side,
    labels: Labels,
    state: Spake2<Ed25519Group>,
}

/// Starts a pairing on the shared secret. `joiner` is the key of the
/// machine that is joining. Returns the state and the message to send.
pub fn start(
    side: Side,
    secret: &[u8],
    admin: &Fingerprint,
    joiner: &Fingerprint,
) -> (Pake, Vec<u8>) {
    start_as(side, secret, admin, joiner, JOIN_LABELS)
}

/// [`start`] for another use of the same exchange, whose proofs are made
/// over `labels`. `admin` is the client's key (side A) and `joiner` the
/// server's (side B).
pub fn start_as(
    side: Side,
    secret: &[u8],
    admin: &Fingerprint,
    joiner: &Fingerprint,
    labels: Labels,
) -> (Pake, Vec<u8>) {
    let (password, a, b) = (
        Password::new(secret),
        Identity::new(admin.as_bytes()),
        Identity::new(joiner.as_bytes()),
    );
    let (state, msg) = match side {
        Side::Admin => Spake2::<Ed25519Group>::start_a(&password, &a, &b),
        Side::Joiner => Spake2::<Ed25519Group>::start_b(&password, &a, &b),
    };
    (
        Pake {
            side,
            labels,
            state,
        },
        msg,
    )
}

impl Pake {
    /// Takes the peer's message. `exporter` is the TLS exporter value of
    /// this connection under [`EXPORTER_LABEL`].
    pub fn finish(self, peer_msg: &[u8], exporter: &[u8]) -> Result<Proofs, PairError> {
        let shared = self
            .state
            .finish(peer_msg)
            .map_err(|_| PairError::BadMessage)?;
        Ok(Proofs {
            side: self.side,
            labels: self.labels,
            key: hmac::Key::new(hmac::HMAC_SHA256, &shared),
            exporter: exporter.to_vec(),
        })
    }
}

/// Proofs of the shared key, bound to the connection.
pub struct Proofs {
    side: Side,
    labels: Labels,
    key: hmac::Key,
    exporter: Vec<u8>,
}

impl Proofs {
    fn message(&self, side: Side) -> Vec<u8> {
        let mut m = side.label(self.labels).to_vec();
        m.extend_from_slice(&self.exporter);
        m
    }

    /// This side's proof, to send.
    pub fn mine(&self) -> Vec<u8> {
        hmac::sign(&self.key, &self.message(self.side))
            .as_ref()
            .to_vec()
    }

    /// Whether the peer's proof is right: it used the same code, on this
    /// same connection. Compared in constant time.
    pub fn check(&self, theirs: &[u8]) -> bool {
        hmac::verify(&self.key, &self.message(self.side.other()), theirs).is_ok()
    }
}

/// Prefixed to the exporter value a viewing key signs in pairing, so the
/// signature can pass for nothing else.
pub const VIEWER_CONTEXT: &[u8] = b"paceremote pair viewer v1\0";

pub(crate) use crate::identity::P256_SPKI_PREFIX;

/// A host's proof that its machine holds the viewing key `viewer`, bound
/// to this connection by `exporter` (the one the pairing proofs use).
pub fn viewer_proof(viewer: &DeviceKey, exporter: &[u8]) -> Result<ViewerKey, IdentityError> {
    Ok(ViewerKey {
        key: viewer.public_key_info().to_vec(),
        proof: viewer.sign(VIEWER_CONTEXT, exporter)?,
    })
}

/// The fingerprint of the viewing key a host named, if its proof is a
/// signature by that very key over this connection's exporter value.
pub fn check_viewer(viewer: &ViewerKey, exporter: &[u8]) -> Option<Fingerprint> {
    let point = viewer.key.strip_prefix(&P256_SPKI_PREFIX[..])?;
    if point.len() != 65 || point[0] != 4 {
        return None;
    }
    let mut message = VIEWER_CONTEXT.to_vec();
    message.extend_from_slice(exporter);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
        .verify(&message, &viewer.proof)
        .ok()?;
    Some(Fingerprint::from_bytes(Sha256::digest(&viewer.key).into()))
}

/// The host's count of wrong codes.
#[derive(Debug)]
pub struct Attempts {
    left: u32,
}

impl Attempts {
    /// No attempts yet.
    pub fn new() -> Self {
        Self { left: ATTEMPTS }
    }

    /// Whether another try may be made.
    pub fn allowed(&self) -> bool {
        self.left > 0
    }

    /// Counts a wrong code. Returns the tries left.
    pub fn failed(&mut self) -> u32 {
        self.left = self.left.saturating_sub(1);
        self.left
    }
}

impl Default for Attempts {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    /// Runs both sides; returns whether each accepted the other's proof.
    fn pair(admin_code: &str, host_code: &str, exporters: (&[u8], &[u8])) -> (bool, bool) {
        let (admin, host) = (fp(1), fp(2));
        let (a, msg_a) = start(Side::Admin, admin_code.as_bytes(), &admin, &host);
        let (h, msg_h) = start(Side::Joiner, host_code.as_bytes(), &admin, &host);
        let a = a.finish(&msg_h, exporters.0).unwrap();
        let h = h.finish(&msg_a, exporters.1).unwrap();
        (h.check(&a.mine()), a.check(&h.mine()))
    }

    #[test]
    fn the_right_code_pairs_and_a_wrong_one_is_refused() {
        assert_eq!(pair("123456", "123456", (b"tls", b"tls")), (true, true));
        assert_eq!(pair("123457", "123456", (b"tls", b"tls")), (false, false));
        // The right code, but relayed between two TLS connections.
        assert_eq!(
            pair("123456", "123456", (b"tls-a", b"tls-b")),
            (false, false)
        );
        // A side's own proof is not accepted as the other side's.
        let (a, _) = start(Side::Admin, b"000000", &fp(1), &fp(2));
        let (_, msg_h) = start(Side::Joiner, b"000000", &fp(1), &fp(2));
        let a = a.finish(&msg_h, b"x").unwrap();
        assert!(!a.check(&a.mine()));
    }

    /// Only a key the host's machine holds is admitted as its viewing key,
    /// and only on the connection its signature was made for.
    #[test]
    fn a_viewing_key_needs_proof_of_holding_it() {
        let viewer = DeviceKey::generate().unwrap();
        let other = DeviceKey::generate().unwrap();
        let proof = viewer_proof(&viewer, b"tls-a").unwrap();
        assert_eq!(check_viewer(&proof, b"tls-a"), Some(viewer.fingerprint()));
        // Relayed to another connection.
        assert_eq!(check_viewer(&proof, b"tls-b"), None);
        // Another device's key, with a signature by this one.
        let claimed = ViewerKey {
            key: other.public_key_info().to_vec(),
            proof: proof.proof.clone(),
        };
        assert_eq!(check_viewer(&claimed, b"tls-a"), None);
        // A signature by the same key over something else.
        let unrelated = ViewerKey {
            key: viewer.public_key_info().to_vec(),
            proof: viewer.sign(b"something else\0", b"tls-a").unwrap(),
        };
        assert_eq!(check_viewer(&unrelated, b"tls-a"), None);
        // Not a P-256 key at all.
        let truncated = ViewerKey {
            key: viewer.public_key_info()[..60].to_vec(),
            proof: proof.proof,
        };
        assert_eq!(check_viewer(&truncated, b"tls-a"), None);
    }
}
