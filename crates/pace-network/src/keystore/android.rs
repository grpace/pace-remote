//! The Android Keystore, on a phone, a tablet or a foldable.
//!
//! The Keystore makes P-256 keys that sign inside it (in the device's
//! trusted environment, or its StrongBox chip where it has one) and never
//! come out. Android reaches it only through its Java classes, so the app
//! gives this module the few calls it needs ([`Keys`], which the Kotlin
//! app implements over `java.security.KeyStore`), once, before it opens
//! the device ([`set_keys`]). Nothing is decided on that side: which key
//! goes where, the note that finds it again and every check are here.
//!
//! - **Held** ([`Keystore`] as a `Holder`): a signing key the Keystore
//!   makes, under an alias the note names. A device's own key.
//!
//! There is no sealing store here: the one key a phone must be able to
//! read, the fleet's root key, is kept by the app behind the screen lock
//! (`pace_client::RootKeyStore`), as on an iPhone.
//!
//! A key made here is not in a backup and does not move to another
//! device: the note's alias finds nothing there, and opening it says so.

use super::{Handle, Holder, Made, Signer, Store};
use std::sync::{Arc, Mutex};

/// What the app's Keystore code does for this module. Every call may be
/// made from any thread. An `Err` is the reason, in words.
pub trait Keys: Send + Sync {
    /// Makes a P-256 signing key under `alias` that never leaves the
    /// Keystore, and returns its public key as an uncompressed point (65
    /// bytes). An alias already in use is an error.
    fn create(&self, alias: &str) -> Result<Vec<u8>, String>;
    /// The public key under `alias`, as an uncompressed point.
    fn public(&self, alias: &str) -> Result<Vec<u8>, String>;
    /// An ECDSA signature over the SHA-256 of `message` by the key under
    /// `alias`, as the DER the platform's `SHA256withECDSA` gives.
    fn sign(&self, alias: &str, message: &[u8]) -> Result<Vec<u8>, String>;
    /// Deletes the key under `alias`, if there is one.
    fn delete(&self, alias: &str);
}

static KEYS: Mutex<Option<Arc<dyn Keys>>> = Mutex::new(None);

/// Gives this module the app's Keystore. Until it is called a new key is
/// a file, with that as the reason, and a key already in the Keystore
/// cannot be opened.
pub fn set_keys(keys: Arc<dyn Keys>) {
    *KEYS.lock().unwrap() = Some(keys);
}

fn keys() -> Result<Arc<dyn Keys>, String> {
    KEYS.lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "the app hasn't given its Android Keystore".to_owned())
}

/// The Keystore, making keys that stay in it.
pub(super) struct Keystore;

/// A key in the Keystore, by its alias.
struct Held {
    keys: Arc<dyn Keys>,
    alias: String,
}

impl Signer for Held {
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String> {
        let der = self.keys.sign(&self.alias, message)?;
        raw_signature(&der).ok_or_else(|| "the Keystore's signature can't be read".to_owned())
    }
}

fn point(bytes: Vec<u8>) -> Result<[u8; 65], String> {
    let point: [u8; 65] = bytes
        .try_into()
        .map_err(|_| "the Keystore's public key isn't a P-256 point".to_owned())?;
    if point[0] != 4 {
        return Err("the Keystore's public key isn't an uncompressed point".to_owned());
    }
    Ok(point)
}

impl Holder for Keystore {
    fn store(&self) -> Store {
        Store::AndroidKeystore
    }

    fn create(&self, _label: &str) -> Result<Made, String> {
        let keys = keys()?;
        // A name of its own, so a key set aside (a device that left its
        // fleet) and the one made after it never share an alias.
        let mut random = [0u8; 8];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut random)
            .map_err(|_| "the system's random source failed".to_owned())?;
        let alias = format!(
            "pace-remote-device-{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let made = point(keys.create(&alias)?)?;
        // Kept only if the alias finds the same key again.
        let again = point(keys.public(&alias)?);
        if again != Ok(made) {
            keys.delete(&alias);
            return Err("the Keystore gave back another key than it made".to_owned());
        }
        let handle = Handle::from([("alias".to_owned(), alias.clone())]);
        Ok((handle, made, Arc::new(Held { keys, alias })))
    }

    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String> {
        let keys = keys()?;
        let alias = handle
            .get("alias")
            .ok_or_else(|| "the note has no alias".to_owned())?
            .clone();
        let point = point(keys.public(&alias)?)?;
        Ok((point, Arc::new(Held { keys, alias })))
    }

    fn forget(&self, handle: &Handle) {
        if let (Ok(keys), Some(alias)) = (keys(), handle.get("alias")) {
            keys.delete(alias);
        }
    }
}

/// An ECDSA signature as DER (`SEQUENCE { INTEGER r, INTEGER s }`) turned
/// into r and s, 32 bytes each. `None` for anything else: bytes after the
/// sequence, a negative or over-long integer, an encoding with more than
/// one length byte (a P-256 signature never needs one).
pub(crate) fn raw_signature(der: &[u8]) -> Option<[u8; 64]> {
    fn integer(input: &[u8]) -> Option<([u8; 32], &[u8])> {
        let (&tag, rest) = input.split_first()?;
        let (&len, rest) = rest.split_first()?;
        if tag != 0x02 || len == 0 || len > 33 || rest.len() < len as usize {
            return None;
        }
        let (value, rest) = rest.split_at(len as usize);
        // Positive: no sign bit set, and a leading zero only to clear it.
        if value[0] & 0x80 != 0 {
            return None;
        }
        let value = match value {
            [0, tail @ ..] if tail.first().is_some_and(|b| b & 0x80 != 0) => tail,
            [0, _, ..] => return None,
            other => other,
        };
        if value.len() > 32 {
            return None;
        }
        let mut out = [0u8; 32];
        out[32 - value.len()..].copy_from_slice(value);
        Some((out, rest))
    }
    let (&tag, rest) = der.split_first()?;
    let (&len, body) = rest.split_first()?;
    if tag != 0x30 || len & 0x80 != 0 || body.len() != len as usize {
        return None;
    }
    let (r, body) = integer(body)?;
    let (s, body) = integer(body)?;
    if !body.is_empty() {
        return None;
    }
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&r);
    out[32..].copy_from_slice(&s);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{
            ECDSA_P256_SHA256_ASN1_SIGNING, ECDSA_P256_SHA256_FIXED, EcdsaKeyPair, KeyPair,
            UnparsedPublicKey,
        },
    };
    use std::collections::HashMap;

    /// A Keystore in memory, signing as Android's does: DER out.
    #[derive(Default)]
    struct Pretend(Mutex<HashMap<String, Vec<u8>>>);

    impl Pretend {
        fn pair(&self, alias: &str) -> Result<EcdsaKeyPair, String> {
            let held = self.0.lock().unwrap();
            let der = held.get(alias).ok_or("no key under that alias")?;
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, der, &SystemRandom::new())
                .map_err(|e| e.to_string())
        }
    }

    impl Keys for Pretend {
        fn create(&self, alias: &str) -> Result<Vec<u8>, String> {
            let der = super::super::generate_pkcs8();
            if self
                .0
                .lock()
                .unwrap()
                .insert(alias.to_owned(), der)
                .is_some()
            {
                return Err("the alias is in use".to_owned());
            }
            self.public(alias)
        }

        fn public(&self, alias: &str) -> Result<Vec<u8>, String> {
            Ok(self.pair(alias)?.public_key().as_ref().to_vec())
        }

        fn sign(&self, alias: &str, message: &[u8]) -> Result<Vec<u8>, String> {
            self.pair(alias)?
                .sign(&SystemRandom::new(), message)
                .map(|s| s.as_ref().to_vec())
                .map_err(|e| e.to_string())
        }

        fn delete(&self, alias: &str) {
            self.0.lock().unwrap().remove(alias);
        }
    }

    /// A key the Keystore holds signs what its public half verifies, is
    /// found again by its note's alias, and is gone once forgotten.
    #[test]
    fn a_held_key_signs_and_is_found_again() {
        let pretend = Arc::new(Pretend::default());
        set_keys(pretend.clone());
        let (handle, point, signer) = Keystore.create("device").unwrap();
        for message in [&b"one"[..], b"two", &[0u8; 300]] {
            let signature = signer.sign(message).unwrap();
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, point)
                .verify(message, &signature)
                .expect("the held key's signature verifies under its public key");
        }
        let (again, _) = Keystore.open(&handle).unwrap();
        assert_eq!(again, point);
        Keystore.forget(&handle);
        assert!(Keystore.open(&handle).is_err());
        assert!(pretend.0.lock().unwrap().is_empty());
    }

    #[test]
    fn only_a_whole_p256_signature_is_read() {
        let mut der = vec![0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02];
        let raw = raw_signature(&der).unwrap();
        assert_eq!((raw[31], raw[63]), (1, 2));
        // A high first byte carries a zero before it, and is 32 bytes.
        let mut high = vec![0x30, 0x26, 0x02, 0x21, 0x00];
        high.extend([0xFF; 32]);
        high.extend([0x02, 0x01, 0x07]);
        let raw = raw_signature(&high).unwrap();
        assert_eq!((&raw[..32], raw[63]), (&[0xFF; 32][..], 7));
        // Bytes after the sequence.
        der.push(0);
        assert!(raw_signature(&der).is_none());
        // A negative integer, a padded one, an empty one, a wrong length.
        assert!(raw_signature(&[0x30, 0x06, 0x02, 0x01, 0x80, 0x02, 0x01, 0x02]).is_none());
        assert!(raw_signature(&[0x30, 0x07, 0x02, 0x02, 0x00, 0x01, 0x02, 0x01, 0x02]).is_none());
        assert!(raw_signature(&[0x30, 0x05, 0x02, 0x00, 0x02, 0x01, 0x02]).is_none());
        assert!(raw_signature(&[0x30, 0x07, 0x02, 0x01, 0x01, 0x02, 0x01, 0x02]).is_none());
        assert!(raw_signature(&[]).is_none());
    }
}
