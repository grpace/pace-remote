//! The browser's half of an invite's proof (docs/protocol.md, section
//! 10.10, "A guest in a browser"). The host's half, and the argument for
//! both, are `pace_network::guest`'s.
//!
//! The browser has pinned the computer's certificate by the hash in the
//! link, and holds a P-256 key it made and cannot read (WebCrypto, not
//! extractable). SPAKE2 runs with the invite's secret as its password and
//! those two as its identities, and each side then proves the shared key
//! over a hash of them and of this exchange's two messages, which the
//! browser's key signs too.

use hmac::{Hmac, Mac};
use pace_protocol::{
    VERSION,
    control::{Control, Purpose, ViewerKey},
    guest::{GuestLink, web},
};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};

/// An exchange begun: the browser's message is on its way.
pub struct Proving {
    pake: Spake2<Ed25519Group>,
    message: Vec<u8>,
    certificate: [u8; 32],
    key: Vec<u8>,
}

/// One whose other half has arrived: the shared key, if both held the same
/// secret, and what the proofs are made over.
pub struct Proved {
    shared: Vec<u8>,
    binding: [u8; 32],
    key: Vec<u8>,
}

impl Proving {
    /// Begins proving `link`'s invite on a connection whose certificate was
    /// pinned as `certificate`, with the browser's public key `key`
    /// (SubjectPublicKeyInfo, DER).
    pub fn begin(link: &GuestLink, certificate: [u8; 32], key: &[u8]) -> Self {
        let (pake, message) = Spake2::<Ed25519Group>::start_a(
            &Password::new(web::password(link.invite, &link.secret)),
            &Identity::new(&Sha256::digest(key)),
            &Identity::new(&certificate),
        );
        Self {
            pake,
            message,
            certificate,
            key: key.to_vec(),
        }
    }

    /// The exchange's first two messages, framed for its stream: which
    /// invite, and the browser's half as `name`.
    pub fn opening(&self, link: &GuestLink, name: &str) -> Vec<u8> {
        let mut out = Control::FleetHello {
            version: VERSION,
            purpose: Purpose::Guest,
            fleet: None,
            invite: Some(link.invite),
        }
        .encode();
        out.extend(
            Control::PairStart {
                name: name.to_owned(),
                spake: self.message.clone(),
                host: None,
                label: None,
                key: Some(self.key.clone()),
            }
            .encode(),
        );
        out
    }

    /// Takes the computer's half. `None` when it is not one.
    pub fn heard(self, from_host: &[u8]) -> Option<Proved> {
        let browser: [u8; 32] = Sha256::digest(&self.key).into();
        let text = web::binding(&self.certificate, &browser, &self.message, from_host)?;
        Some(Proved {
            shared: self.pake.finish(from_host).ok()?,
            binding: Sha256::digest(text).into(),
            key: self.key,
        })
    }
}

impl Proved {
    fn mac(&self, label: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.shared).expect("any length will do");
        mac.update(label);
        mac.update(&self.binding);
        mac
    }

    /// What the browser's key signs (ECDSA with SHA-256, r and s as 64
    /// bytes, as WebCrypto gives it).
    pub fn to_sign(&self) -> Vec<u8> {
        web::signed(&self.binding)
    }

    /// The browser's proof, with that signature, framed for its stream.
    pub fn confirm(&self, signature: Vec<u8>) -> Vec<u8> {
        Control::PairConfirm {
            mac: self.mac(web::DEVICE_LABEL).finalize().into_bytes().to_vec(),
            viewer: Some(ViewerKey {
                key: self.key.clone(),
                proof: signature,
            }),
            vouch: None,
        }
        .encode()
    }

    /// Whether the computer proved the same secret back. Until it has, it
    /// may be anyone's.
    pub fn check(&self, theirs: &[u8]) -> bool {
        self.mac(web::HOST_LABEL).verify_slice(theirs).is_ok()
    }
}
