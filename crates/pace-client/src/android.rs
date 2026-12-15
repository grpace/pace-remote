//! What only the Android app gives the core: its Keystore.
//!
//! Android's Keystore is reached through Java classes, so the app wraps
//! the four calls the core's key store needs and hands them over before
//! it opens the device. Which key goes there, how it is found again and
//! every check stay in `pace_network::keystore`; the app decides nothing.

use crate::ClientError;
use std::sync::Arc;

/// The Android Keystore, as the app reaches it
/// (`java.security.KeyStore`, "AndroidKeyStore"). Called from any thread.
#[uniffi::export(with_foreign)]
pub trait AndroidKeystore: Send + Sync {
    /// Makes a P-256 signing key under `alias` that never leaves the
    /// Keystore; returns its public key as an uncompressed point (65
    /// bytes).
    fn create(&self, alias: String) -> Result<Vec<u8>, ClientError>;
    /// The public key under `alias`, as an uncompressed point.
    fn public(&self, alias: String) -> Result<Vec<u8>, ClientError>;
    /// `SHA256withECDSA` over `message` by the key under `alias`: the
    /// signature as DER.
    fn sign(&self, alias: String, message: Vec<u8>) -> Result<Vec<u8>, ClientError>;
    /// Deletes the key under `alias`, if there is one.
    fn delete(&self, alias: String);
}

struct Keys(Arc<dyn AndroidKeystore>);

impl pace_network::keystore::AndroidKeys for Keys {
    fn create(&self, alias: &str) -> Result<Vec<u8>, String> {
        self.0.create(alias.to_owned()).map_err(|e| e.to_string())
    }

    fn public(&self, alias: &str) -> Result<Vec<u8>, String> {
        self.0.public(alias.to_owned()).map_err(|e| e.to_string())
    }

    fn sign(&self, alias: &str, message: &[u8]) -> Result<Vec<u8>, String> {
        self.0
            .sign(alias.to_owned(), message.to_vec())
            .map_err(|e| e.to_string())
    }

    fn delete(&self, alias: &str) {
        self.0.delete(alias.to_owned())
    }
}

/// Gives the core the app's Keystore. Call it once, before
/// `Device::open`: this device's key is then made in the Keystore, which
/// signs with it and never gives it out. Without it a new key is a file
/// only the app can read, and `Device::key_storage` says so.
#[uniffi::export]
pub fn set_android_keystore(keystore: Arc<dyn AndroidKeystore>) {
    pace_network::keystore::set_android_keys(Arc::new(Keys(keystore)));
}
