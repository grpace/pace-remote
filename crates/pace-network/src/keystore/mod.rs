//! Where a private key is kept.
//!
//! Every key Pace Remote makes is a P-256 key: a device's, a host's, the
//! fleet's root key. A key in a file its owner can read travels with a
//! copied home folder, so a key goes to the best place its system has for
//! it, and the folder keeps only a note of where that is
//! (`device-key.json`, where `device-key.pem` would be).
//!
//! There are two ways to keep a key, and which one a key gets follows from
//! what it is for ([`KeyUse`]):
//!
//! - **Held**: made inside the TPM, the Secure Enclave or Windows' key
//!   store, where it signs and from where nothing can read it, this
//!   program included. For a key that never has to move: a device's.
//! - **Sealed**: an ordinary key, encrypted by something that stays on
//!   this machine (a TPM, a Secure Enclave key, Windows data protection)
//!   or kept in the account's keyring, and opened into this program's
//!   memory to sign. For a key its holder must be able to read: a host's
//!   (it moves to the system service and back), the root key (it is
//!   handed to other admin devices), and any key that existed as a file
//!   before, since hardware takes in no key it did not make.
//!
//! A keyring or Keychain can ask a person for a password, so it holds only
//! keys a person is there for ([`KeyUse::attended`]): a host that waits
//! for someone to type one after a restart is a computer nobody can reach.
//!
//! Where no store can be used the key is a file as before, and the reason
//! is kept for `pace doctor` and the apps to show ([`Kept::why`]).
//!
//! The root key is the one key that changes the fleet, and it asks for its
//! person before it signs ([`Presence`]): through the system where the
//! system keeps the key for this program alone and asks for the person
//! (a Mac's Keychain, for a signed copy of Pace Remote), and otherwise
//! with a passphrase the person chose, typed in the app or a terminal.
//! Whatever asks says what the key is wanted for: every opening of the
//! root key names its change ([`load_root_with_impact`]). An AI agent running as the
//! same account can read every file the account can, so a root key that
//! signs unasked is a fleet the agent can change; a device where nobody
//! could be asked keeps it that way and says so (`pace status`,
//! `pace doctor`).
//!
//! A key is never replaced without being asked: when the note names a
//! store that will not give the key up (a folder restored onto another
//! computer, a TPM that was cleared, a locked keyring), opening it is an
//! error that says so. docs/security.md, "Where Keys Live".

#[cfg(any(target_os = "android", test))]
mod android;
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple;
mod presence;
#[cfg(target_os = "linux")]
mod secret_service;
mod terminal;
#[cfg(target_os = "linux")]
mod tpm;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "android")]
pub use android::{Keys as AndroidKeys, set_keys as set_android_keys};
pub use presence::{
    Ask, Asker, Asking, DIFFERENT, KeyImpact, Presence, SHORTEST, SecretBytes, UnlockWindow, WALK,
    Weak, done, is_unlocked, let_go, lock_now, set_asker, set_unlock_window, unlock_remaining,
    unlock_window, weak,
};
pub use terminal::{Terminal, ask_hidden};

/// What a key is opened for when its caller has no more to say: a key
/// that asks nobody (a device's, a host's), which shows it to nobody.
const USE: &str = "use your fleet's key";

/// The longest a change's words are, as a question shows them.
const WORDS: usize = 160;

/// The change a root key is opened for, as whatever asks the person will
/// show it: one line, of a length a dialog holds. The words come from
/// this program, but the names in them (a device, a group) are a
/// person's, and nothing typed as a name may add a line to a system
/// dialog or push the rest of it out of sight.
pub fn worded(to: &str) -> String {
    let mut line = String::new();
    for word in to.split(|c: char| c.is_whitespace() || c.is_control()) {
        if word.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if line.chars().count() > WORDS {
        line = line.chars().take(WORDS - 1).collect();
        line.push('…');
    }
    line
}

/// Whether a key that asks for its person may put its question to them.
#[derive(Clone, Copy)]
enum Asked<'a> {
    /// Yes, for this change, which the question names, and its impact.
    To(&'a str, KeyImpact),
    /// No: something the device does by itself. The key opens only if
    /// that takes no question.
    Never,
}

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The variable that says where new keys go: `file` keeps them in files
/// as before this module, `auto` uses the best store there is. Unset is
/// `auto`, except under the stand-in guard ([`crate::standin`]), where it
/// is `file`: a stand-in machine has no keyring or TPM of its own, and
/// must not use its maker's. It never changes where a key that is already
/// kept is read from.
pub const VARIABLE: &str = "PACE_KEY_STORE";

/// Where this process was told new keys go ([`VARIABLE`]), for handing on
/// to a service or a step that does not inherit its environment. Only a
/// value this module knows is passed on.
pub fn choice() -> Option<&'static str> {
    match std::env::var(VARIABLE).ok().as_deref() {
        Some("file") => Some("file"),
        Some("auto") => Some("auto"),
        _ => None,
    }
}

/// What a key is for, which decides how it may be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyUse {
    /// A device that views: used with a person there, never moved.
    Device,
    /// A host's: used with nobody there, and moved between the computer's
    /// accounts when its system service is installed or removed.
    Host,
    /// The fleet's root key: used with a person there, and handed to
    /// other admin devices.
    Root,
}

impl KeyUse {
    /// Whether the key's holder must be able to read it back.
    pub fn movable(self) -> bool {
        matches!(self, Self::Host | Self::Root)
    }

    /// Whether a person is there whenever the key is used, so a store
    /// that may ask for a password can hold it.
    pub fn attended(self) -> bool {
        matches!(self, Self::Device | Self::Root)
    }
}

/// A place a key can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Store {
    /// Nowhere: made for this run only.
    Memory,
    /// A file only its owner can read.
    File,
    /// Held by the computer's TPM (Linux).
    Tpm,
    /// Sealed by the computer's TPM (Linux).
    TpmSealed,
    /// In the account's keyring, through the Secret Service (Linux).
    SecretService,
    /// Held by the Secure Enclave (macOS, iOS).
    SecureEnclave,
    /// Sealed by a Secure Enclave key (macOS, iOS).
    SecureEnclaveSealed,
    /// In the account's Keychain (macOS, iOS).
    Keychain,
    /// Held by the TPM through the Platform Crypto Provider (Windows).
    PlatformCrypto,
    /// Held by Windows' software key store, marked never to be exported.
    KeyStorage,
    /// Sealed by Windows data protection for the account.
    DataProtection,
    /// Sealed by Windows data protection for the computer: a host's key
    /// in the folder its service and its owner share.
    DataProtectionMachine,
    /// In the Mac's data protection Keychain, in the access group of the
    /// signed copy of Pace Remote that put it there, behind Touch ID or
    /// the account's password each time it is read: the root key.
    KeychainPresence,
    /// In the note itself, encrypted with a passphrase its person types:
    /// the root key, where no store takes it.
    Passphrase,
    /// Held by the Android Keystore: the device's trusted environment, or
    /// its StrongBox chip.
    AndroidKeystore,
}

impl Store {
    /// Whether the key cannot be read out of the store at all.
    pub fn held(self) -> bool {
        matches!(
            self,
            Self::Tpm
                | Self::SecureEnclave
                | Self::PlatformCrypto
                | Self::KeyStorage
                | Self::AndroidKeystore
        )
    }

    /// Whether hardware stands behind it: a copy of the disk does not
    /// carry the key.
    pub fn hardware(self) -> bool {
        matches!(
            self,
            Self::Tpm
                | Self::TpmSealed
                | Self::SecureEnclave
                | Self::SecureEnclaveSealed
                | Self::PlatformCrypto
                | Self::AndroidKeystore
        )
    }

    /// Whether the store itself asks for the person each time the key is
    /// opened, and for this program alone: the system gives what the
    /// store keeps only to the program that kept it, by its signature,
    /// so no other program running as the same account can raise the
    /// store's question for this key or put its own words in it. A root
    /// key goes to no store that asks on behalf of any program (a Secure
    /// Enclave key found by a blob in the owner's folder, a Windows Hello
    /// key found by its name): that proves the person was there, and
    /// nothing about which program they answered or what for.
    pub fn asks(self) -> bool {
        matches!(self, Self::KeychainPresence)
    }

    /// Where the key is, to finish "The key is kept …".
    pub fn says(self) -> &'static str {
        match self {
            Self::Memory => "in memory, for this run only",
            Self::File => "in a file only your account can read",
            Self::Tpm | Self::PlatformCrypto => "in this computer's TPM, which never gives it out",
            Self::TpmSealed => "sealed by this computer's TPM",
            Self::SecretService => "in your keyring",
            Self::SecureEnclave => "in the Secure Enclave, which never gives it out",
            Self::SecureEnclaveSealed => "sealed by the Secure Enclave",
            Self::Keychain => "in your Keychain",
            Self::KeyStorage => "in Windows' key store, marked never to be exported",
            Self::DataProtection => "sealed by Windows for your account",
            Self::DataProtectionMachine => "sealed by Windows for this computer",
            Self::KeychainPresence => {
                "in your Keychain, for Pace Remote alone, which asks for Touch ID or your \
                 password to read it"
            }
            Self::Passphrase => "in this folder, encrypted with your passphrase",
            Self::AndroidKeystore => "in the Android Keystore, which never gives it out",
        }
    }

    /// The store's name in a few words: "TPM", "Keyring".
    pub fn name(self) -> &'static str {
        match self {
            Self::Memory => "Memory",
            Self::File => "File",
            Self::Tpm | Self::TpmSealed | Self::PlatformCrypto => "TPM",
            Self::SecretService => "Keyring",
            Self::SecureEnclave | Self::SecureEnclaveSealed => "Secure Enclave",
            Self::Passphrase => "Passphrase",
            Self::Keychain | Self::KeychainPresence => "Keychain",
            Self::KeyStorage => "Windows Key Store",
            Self::DataProtection | Self::DataProtectionMachine => "Windows Data Protection",
            Self::AndroidKeystore => "Android Keystore",
        }
    }
}

/// Where a key is kept, and why not somewhere better.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub store: Store,
    /// For a key in a file: why no store took it, in a sentence without
    /// its full stop. `None` when files were asked for ([`VARIABLE`]).
    pub why: Option<String>,
}

impl Kept {
    fn in_store(store: Store) -> Self {
        Self { store, why: None }
    }
}

/// Why a key could not be made, opened or kept.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error("cannot read or write {path}: {source}")]
    Io { path: String, source: io::Error },
    #[error("{path} doesn't hold a P-256 key: {reason}")]
    Bad { path: String, reason: String },
    #[error(
        "the key that {note} names is kept {}, and couldn't be opened there: {reason}. {advice}",
        .store.says()
    )]
    Unopened {
        note: String,
        store: Store,
        reason: String,
        advice: String,
    },
    #[error(
        "{pem} and {note} both name a key for this place, and they are different keys. Move the \
         one that isn't this device's out of the folder"
    )]
    Two { pem: String, note: String },
    #[error(
        "the fleet key asks for you before it signs, and there is nobody to ask here. Make this \
         change in the Pace Remote app, or run the command in a terminal"
    )]
    NobodyToAsk,
    #[error("nothing was changed: {0}")]
    Declined(String),
    #[error(
        "this program can't ask you how the fleet key is to be protected on this computer, so it \
         didn't take the key"
    )]
    Unasked,
}

/// What to do with a root key that arrives where nobody can be asked how
/// to protect it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unasked {
    /// Keep it unprotected and say so: a key made here by a script, on a
    /// device with no person at it.
    Keep,
    /// Refuse it: another admin device is handing this one an existing
    /// fleet's key (Make Admin), in whatever program next took the
    /// roster, and one that cannot ask must not take it unprotected.
    Refuse,
}

/// A private key that signs where it is kept.
pub trait Signer: Send + Sync {
    /// An ECDSA signature by this key over the SHA-256 of `message`: r
    /// and s, 32 bytes each.
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String>;
}

/// What a store needs to find a key again: names and wrapped blobs, none
/// of them the key.
pub type Handle = BTreeMap<String, String>;

/// A key a store just made: what finds it again, its public point, and
/// the means to sign with it.
pub type Made = (Handle, [u8; 65], Arc<dyn Signer>);

/// A store that makes keys and never gives them out.
pub trait Holder {
    /// Which store this is.
    fn store(&self) -> Store;
    /// Makes a key. `Err` says why this store cannot be used here.
    fn create(&self, label: &str) -> Result<Made, String>;
    /// The key `handle` names: its public point as the store gives it,
    /// and the means to sign with it.
    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String>;
    /// Deletes what the store keeps for `handle`, if it keeps anything.
    fn forget(&self, _handle: &Handle) {}
}

/// A store that keeps a key's bytes where only this machine, or this
/// account on it, can read them.
pub trait Sealer {
    /// Which store this is.
    fn store(&self) -> Store;
    /// Keeps `secret`. `Err` says why this store cannot be used here.
    fn seal(&self, secret: &[u8], label: &str) -> Result<Handle, String>;
    /// Gives back what `seal` kept under `handle`. `to` is what it is
    /// wanted for, for a store that asks the person to say in its
    /// question; any other store has nobody to tell.
    fn unseal(&self, handle: &Handle, to: &str) -> Result<Vec<u8>, String>;
    /// Lets go of what `seal` kept, where the store holds a copy.
    fn forget(&self, _handle: &Handle) {}
    /// Whether this store could take a key now, found out without
    /// keeping anything or asking anyone. Only a store that asks for the
    /// person need say: one that cannot put its question on a screen
    /// from here is not ready.
    fn ready(&self) -> Result<(), String> {
        Ok(())
    }
}

/// The stores a machine has.
pub trait Stores {
    /// The stores that can make a key for `use_` that never leaves, best
    /// first. Empty for a key that must be readable.
    fn holders(&self, use_: KeyUse) -> Vec<Box<dyn Holder>>;
    /// The stores that can keep a readable key for `use_` at `path`, best
    /// first.
    fn sealers(&self, use_: KeyUse, path: &Path) -> Vec<Box<dyn Sealer>>;
    /// The store `store` that makes keys, when this system has it.
    fn holder(&self, store: Store) -> Option<Box<dyn Holder>>;
    /// The store `store` that keeps keys sealed, when this system has it.
    fn sealer(&self, store: Store) -> Option<Box<dyn Sealer>>;
    /// Who can be asked for the root key's passphrase.
    fn asking(&self) -> Asking;
    /// Who can be asked to open a key already behind a passphrase. Where
    /// new keys go never changes how one already kept is read
    /// ([`VARIABLE`]), so this holds where [`Stores::asking`] is off.
    fn asking_to_open(&self) -> Asking {
        self.asking()
    }
}

/// Whether this program is root on a Mac, where a host's key stays a file
/// in root's own folder and is not sealed. macOS reaches the Secure Enclave
/// through one of several token daemons: a launch daemon through the
/// system's, and root started by `sudo` through that of the person who ran
/// it, because it stays in their session. The enclave refuses a key through
/// any daemon but the one that sealed it (`e007c013`), so a key the system
/// service sealed could not be opened by `sudo pace share off` to give it
/// back, and one sealed under `sudo` could not be opened by the service.
fn root_on_a_mac() -> bool {
    #[cfg(target_os = "macos")]
    // SAFETY: geteuid has no arguments and cannot fail.
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(target_os = "macos"))]
    let root = false;
    root
}

/// This machine's own stores, as [`VARIABLE`] and the stand-in guard
/// allow.
pub struct System;

impl System {
    /// Whether new keys stay in files because that was asked for.
    fn files_only() -> bool {
        match std::env::var(VARIABLE).ok().as_deref() {
            Some("file") => true,
            Some("auto") => false,
            _ => crate::standin::only(),
        }
    }

    /// The stores this kind of system has that can make a key for `use_`
    /// and never give it out, best first. None for a key its holder must
    /// be able to read.
    pub fn holding_stores(use_: KeyUse) -> Vec<Store> {
        if use_.movable() {
            Vec::new()
        } else if cfg!(target_os = "linux") {
            vec![Store::Tpm]
        } else if cfg!(any(target_os = "macos", target_os = "ios")) {
            vec![Store::SecureEnclave]
        } else if cfg!(windows) {
            vec![Store::PlatformCrypto, Store::KeyStorage]
        } else if cfg!(target_os = "android") {
            vec![Store::AndroidKeystore]
        } else {
            Vec::new()
        }
    }

    /// The stores this kind of system has that can keep a readable key
    /// for `use_` at `path`, best first. One that may ask a person for a
    /// password is offered only a key a person is there for.
    pub fn sealing_stores(use_: KeyUse, path: &Path) -> Vec<Store> {
        let mut stores = Vec::new();
        // The root key goes first to a store that asks for its person,
        // where the system has one that asks for this program alone
        // ([`Store::asks`]): a Mac's Keychain. Windows has none: Windows
        // Hello opens a key for any program that knows its name.
        if use_ == KeyUse::Root && cfg!(target_os = "macos") {
            stores.push(Store::KeychainPresence);
        }
        if cfg!(target_os = "linux") {
            stores.push(Store::TpmSealed);
            if use_.attended() {
                stores.push(Store::SecretService);
            }
        } else if cfg!(any(target_os = "macos", target_os = "ios")) {
            if !(use_ == KeyUse::Host && root_on_a_mac()) {
                stores.push(Store::SecureEnclaveSealed);
            }
            if use_.attended() {
                stores.push(Store::Keychain);
            }
        } else if cfg!(windows) {
            // A host's key in the folder a Windows service shares with
            // its owner is read by both, so it is sealed for the
            // computer; every other key for the account alone.
            let shared = use_ == KeyUse::Host
                && crate::machine::dir().is_some_and(|machine| path.starts_with(machine));
            stores.push(if shared {
                Store::DataProtectionMachine
            } else {
                Store::DataProtection
            });
        }
        stores
    }
}

impl Stores for System {
    fn holders(&self, use_: KeyUse) -> Vec<Box<dyn Holder>> {
        if Self::files_only() {
            return Vec::new();
        }
        Self::holding_stores(use_)
            .into_iter()
            .filter_map(|store| self.holder(store))
            .collect()
    }

    fn sealers(&self, use_: KeyUse, path: &Path) -> Vec<Box<dyn Sealer>> {
        if Self::files_only() {
            return Vec::new();
        }
        Self::sealing_stores(use_, path)
            .into_iter()
            .filter_map(|store| self.sealer(store))
            .collect()
    }

    fn holder(&self, store: Store) -> Option<Box<dyn Holder>> {
        match store {
            #[cfg(target_os = "linux")]
            Store::Tpm => Some(Box::new(tpm::Tpm::default())),
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Store::SecureEnclave => Some(Box::new(apple::Enclave)),
            #[cfg(windows)]
            Store::PlatformCrypto => Some(Box::new(windows::KeyStore::platform())),
            #[cfg(windows)]
            Store::KeyStorage => Some(Box::new(windows::KeyStore::software())),
            #[cfg(target_os = "android")]
            Store::AndroidKeystore => Some(Box::new(android::Keystore)),
            _ => None,
        }
    }

    fn sealer(&self, store: Store) -> Option<Box<dyn Sealer>> {
        match store {
            #[cfg(target_os = "linux")]
            Store::TpmSealed => Some(Box::new(tpm::Tpm::default())),
            #[cfg(target_os = "linux")]
            Store::SecretService => Some(Box::new(secret_service::SecretService)),
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Store::SecureEnclaveSealed => Some(Box::new(apple::Enclave)),
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            Store::Keychain => Some(Box::new(apple::Keychain)),
            #[cfg(windows)]
            Store::DataProtection => Some(Box::new(windows::DataProtection::user())),
            #[cfg(windows)]
            Store::DataProtectionMachine => Some(Box::new(windows::DataProtection::machine())),
            #[cfg(target_os = "macos")]
            Store::KeychainPresence => Some(Box::new(apple::KeychainPresence)),
            _ => None,
        }
    }

    fn asking(&self) -> Asking {
        // Keys kept as files on purpose: no passphrase either.
        if Self::files_only() {
            return Asking::Off;
        }
        Self.asking_to_open()
    }

    fn asking_to_open(&self) -> Asking {
        presence::asker().map_or(Asking::Nobody, Asking::Somebody)
    }
}

/// A key in this program's memory, signing with ring.
pub(crate) struct Software {
    pair: EcdsaKeyPair,
}

impl Software {
    pub(crate) fn from_pkcs8(der: &[u8]) -> Result<Self, String> {
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, der, &SystemRandom::new())
            .map(|pair| Self { pair })
            .map_err(|_| "it isn't a P-256 key in PKCS#8".to_owned())
    }

    pub(crate) fn point(&self) -> [u8; 65] {
        self.pair
            .public_key()
            .as_ref()
            .try_into()
            .expect("ring gives a P-256 key as an uncompressed point")
    }
}

impl Signer for Software {
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String> {
        let signature = self
            .pair
            .sign(&SystemRandom::new(), message)
            .map_err(|_| "signing failed".to_owned())?;
        signature
            .as_ref()
            .try_into()
            .map_err(|_| "the signature isn't 64 bytes".to_owned())
    }
}

/// A new key, as PKCS#8 DER.
pub fn generate_pkcs8() -> Vec<u8> {
    EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .expect("the system's random source works")
        .as_ref()
        .to_vec()
}

/// PKCS#8 DER as the PEM a key file holds.
pub fn pem_of(der: &[u8]) -> String {
    let body = B64.encode(der);
    let mut out = String::from("-----BEGIN PRIVATE KEY-----\n");
    for line in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str("-----END PRIVATE KEY-----\n");
    out
}

/// The PKCS#8 DER in a key file's PEM.
pub fn der_of(pem: &str) -> Result<Vec<u8>, String> {
    let body: String = pem
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with("-----"))
        .collect();
    if !pem.contains("BEGIN PRIVATE KEY") {
        return Err("it isn't a PEM private key".to_owned());
    }
    B64.decode(body).map_err(|e| e.to_string())
}

/// A key, opened.
pub struct Opened {
    pub signer: Arc<dyn Signer>,
    /// The public key, as an uncompressed point.
    pub point: [u8; 65],
    /// The key itself, when its holder may read it: a sealed key, a key
    /// in a file. `None` for a key held in hardware.
    pub pkcs8: Option<Arc<Vec<u8>>>,
    pub kept: Kept,
    /// The self-signed certificate kept beside a held key, so that
    /// opening it asks the hardware for no signature.
    pub certificate: Option<Vec<u8>>,
}

impl Opened {
    fn software(
        pkcs8: Vec<u8>,
        kept: Kept,
        bad: impl Fn(String) -> KeyError,
    ) -> Result<Self, KeyError> {
        let key = Software::from_pkcs8(&pkcs8).map_err(bad)?;
        Ok(Self {
            point: key.point(),
            signer: Arc::new(key),
            pkcs8: Some(Arc::new(pkcs8)),
            kept,
            certificate: None,
        })
    }

    /// A key the system opened from what the TPM sealed, for this run.
    pub(crate) fn sealed_by_tpm(pkcs8: Vec<u8>) -> Result<Self, KeyError> {
        Self::software(pkcs8, Kept::in_store(Store::TpmSealed), |reason| {
            KeyError::Bad {
                path: "the credential".to_owned(),
                reason,
            }
        })
    }

    /// A key that lives for this run only.
    pub fn in_memory(pkcs8: Vec<u8>) -> Result<Self, KeyError> {
        Self::software(pkcs8, Kept::in_store(Store::Memory), |reason| {
            KeyError::Bad {
                path: "the key given".to_owned(),
                reason,
            }
        })
    }
}

/// The note a folder keeps in place of a key: where the key is.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Note {
    /// For whoever opens the file.
    about: String,
    kept: Store,
    /// The public key: an uncompressed P-256 point, base64.
    public: String,
    #[serde(default)]
    handle: Handle,
    /// A held key's self-signed certificate, base64 DER.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    certificate: Option<String>,
    /// For a root key encrypted with its person's passphrase before it
    /// was kept: what opens it again, with the passphrase.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passphrase: Option<presence::Wrap>,
}

const ABOUT: &str = "Pace Remote keeps a private key outside this folder, in the store named \
                     here. This file says where and holds the public half; the key itself isn't \
                     in it. Deleting it loses the key.";

impl Note {
    fn new(kept: Store, point: &[u8; 65], handle: Handle) -> Self {
        Self {
            about: ABOUT.to_owned(),
            kept,
            public: B64.encode(point),
            handle,
            certificate: None,
            passphrase: None,
        }
    }

    fn point(&self) -> Option<[u8; 65]> {
        B64.decode(&self.public).ok()?.try_into().ok()
    }

    fn presence(&self) -> Presence {
        if self.kept.asks() {
            Presence::System(self.kept)
        } else if self.passphrase.is_some() {
            Presence::Passphrase
        } else {
            Presence::Unasked
        }
    }
}

/// An entry Pace Remote keeps in one of this account's stores, found by
/// listing the store, whether or not a note still names it: what a folder
/// deleted without `pace keys` leaves behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub store: Store,
    pub handle: Handle,
    /// The label the store shows it under, when it has one.
    pub label: String,
}

impl Entry {
    /// Its name in the store, as a person can look it up there.
    pub fn name(&self) -> String {
        self.handle
            .get("id")
            .or_else(|| self.handle.get("name"))
            .cloned()
            .unwrap_or_default()
    }

    /// Whether the note beside `pem` names this entry.
    pub fn named_by(&self, pem: &Path) -> bool {
        read_note(&note_path(pem))
            .ok()
            .flatten()
            .is_some_and(|n| same_store(n.kept, self.store) && same_handle(&n.handle, &self.handle))
    }
}

/// Whether two notes' stores keep their entries in the same place: a
/// Keychain item is one, read with Touch ID or not.
fn same_store(a: Store, b: Store) -> bool {
    let keychain = |s| matches!(s, Store::Keychain | Store::KeychainPresence);
    a == b || (keychain(a) && keychain(b))
}

/// Whether a note's handle names the entry listed with `listed`: by the
/// key the store finds it by.
fn same_handle(noted: &Handle, listed: &Handle) -> bool {
    ["id", "name"]
        .iter()
        .any(|k| noted.get(*k).is_some_and(|v| listed.get(*k) == Some(v)))
}

/// Every entry of Pace Remote's in this account's stores that keep one of
/// their own (a keyring item, a named Windows key, a Keychain item), and
/// each store that could not be listed, with why. Under the stand-in guard
/// (or with keys in files asked for) no store is looked at: the stores are
/// the person's own.
pub fn entries() -> (Vec<Entry>, Vec<(Store, String)>) {
    let (mut found, mut failed) = (Vec::new(), Vec::new());
    if System::files_only() {
        return (found, failed);
    }
    let mut take = |store: Store, listed: Result<Vec<(Handle, String)>, String>| match listed {
        Ok(items) => found.extend(items.into_iter().map(|(handle, label)| Entry {
            store,
            handle,
            label,
        })),
        Err(why) => failed.push((store, why)),
    };
    #[cfg(target_os = "linux")]
    take(Store::SecretService, secret_service::list());
    #[cfg(windows)]
    for store in [windows::KeyStore::platform(), windows::KeyStore::software()] {
        take(store.kind(), store.list());
    }
    #[cfg(target_os = "macos")]
    take(Store::Keychain, apple::list());
    #[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
    let _ = &mut take;
    (found, failed)
}

/// Takes an entry out of its store. A keyring that is locked asks for its
/// password first.
pub fn remove(entry: &Entry) {
    if let Some(holder) = System.holder(entry.store) {
        holder.forget(&entry.handle);
    } else if let Some(sealer) = System.sealer(entry.store) {
        sealer.forget(&entry.handle);
    }
}

/// Where the note for the key file `pem` is: the same name, as `.json`.
pub fn note_path(pem: &Path) -> PathBuf {
    pem.with_extension("json")
}

fn io_err(path: &Path) -> impl Fn(io::Error) -> KeyError + '_ {
    move |source| KeyError::Io {
        path: path.display().to_string(),
        source,
    }
}

fn read_note(path: &Path) -> Result<Option<Note>, KeyError> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| KeyError::Bad {
                path: path.display().to_string(),
                reason: e.to_string(),
            }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// Writes the note whole or not at all: beside its place, private from
/// the start, then moved in.
fn write_note(path: &Path, note: &Note) -> Result<(), KeyError> {
    let text = serde_json::to_string_pretty(note).expect("a note is plain data");
    let beside = path.with_extension("json.new");
    let _ = fs::remove_file(&beside);
    crate::identity::write_private(&beside, text.as_bytes()).map_err(io_err(&beside))?;
    fs::rename(&beside, path).map_err(io_err(path))
}

fn read_pem(path: &Path) -> Result<Option<Vec<u8>>, KeyError> {
    match fs::read_to_string(path) {
        Ok(pem) => der_of(&pem).map(Some).map_err(|reason| KeyError::Bad {
            path: path.display().to_string(),
            reason,
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// One program at a time makes or moves the key at `pem`: the app starts
/// several that all want it at once. The lock is a file beside the key,
/// held until the returned value is dropped. Where the folder's file
/// system has no locks the work goes on without one, as it did before.
///
/// A link at the lock's name is not followed: the folder may be one a
/// less privileged account writes, and a program running with more rights
/// would otherwise make a file wherever that link pointed.
fn lock(pem: &Path) -> Option<fs::File> {
    let path = pem.with_extension("lock");
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    // FILE_FLAG_OPEN_REPARSE_POINT: a link's own entry, never its target.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let file = options.open(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.lock().ok()?;
    Some(file)
}

fn advice(store: Store, note: &Path) -> String {
    match store {
        Store::SecretService => "Unlock your keyring (sign in at the computer, or open your \
                                 password manager) and try again"
            .to_owned(),
        Store::Keychain => "Unlock your Keychain, or allow Pace Remote to use the item when \
                            the Mac asks, and try again"
            .to_owned(),
        Store::KeychainPresence => "Make the change at the Mac itself, in the Pace Remote app, \
                                    and answer when it asks. The Mac gives this key only to the \
                                    signed copy of Pace Remote that kept it: a copy built from \
                                    source, or signed by someone else, is not that one"
            .to_owned(),
        // Seen on a Mac: the enclave refuses a program of the account
        // that is outside its login session (an administrator's prompt
        // that became the account, a session that is logging out), and
        // the key is fine. Deleting it then would lose it for nothing.
        Store::SecureEnclave | Store::SecureEnclaveSealed => format!(
            "The Secure Enclave opens this key only for a program in this account's own \
             login session: try again from the Pace Remote app or a Terminal at the Mac, \
             while you are logged in. Only if it still fails there, and this folder was \
             copied or restored from another Mac, is the key gone for good: then delete {} \
             and this device makes a new key, which the fleet has to be given (remove this \
             device from the fleet on an admin device, then add it again)",
            note.display()
        ),
        _ => format!(
            "If this folder was copied or restored from another computer, or the computer's \
             security chip was reset, the key is gone for good: delete {} and this device \
             makes a new key, which the fleet has to be given (remove this device from the \
             fleet on an admin device, then add it again)",
            note.display()
        ),
    }
}

/// How many passphrases a person may try before the change is given up.
const TRIES: usize = 3;

fn open_note(
    stores: &dyn Stores,
    note_at: &Path,
    note: &Note,
    asked: Asked,
) -> Result<Opened, KeyError> {
    let unopened = |reason: String| KeyError::Unopened {
        note: note_at.display().to_string(),
        store: note.kept,
        reason,
        advice: advice(note.kept, note_at),
    };
    let expected = note
        .point()
        .ok_or_else(|| unopened("the note's public key can't be read".to_owned()))?;
    let other_key = || unopened("the store holds a different key than the note names".to_owned());
    if let Some(holder) = stores.holder(note.kept) {
        let (point, signer) = holder.open(&note.handle).map_err(unopened)?;
        if point != expected {
            return Err(other_key());
        }
        return Ok(Opened {
            signer,
            point,
            pkcs8: None,
            kept: Kept::in_store(note.kept),
            certificate: note.certificate.as_deref().and_then(|c| B64.decode(c).ok()),
        });
    }
    let asks = note.presence() != Presence::Unasked;
    let (to, impact) = match asked {
        Asked::To(to, impact) => (worded(to), impact),
        Asked::Never => (String::new(), KeyImpact::Routine),
    };
    if asks {
        // One answer covers one change, which may read the key twice,
        // and no other change (except routine edits inside an Admin Unlock
        // window; Sensitive operations always ask fresh).
        let covered = match asked {
            Asked::To(_, impact) => presence::opened(note_at, &expected, Some(&to), impact),
            Asked::Never => presence::opened(note_at, &expected, None, KeyImpact::Routine),
        };
        if let Some(pkcs8) = covered {
            return Opened::software(
                pkcs8.as_slice().to_vec(),
                Kept::in_store(note.kept),
                unopened,
            );
        }
        if matches!(asked, Asked::Never) {
            return Err(KeyError::NobodyToAsk);
        }
    }
    let sealed = if note.kept == Store::Passphrase {
        note.handle
            .get("wrapped")
            .and_then(|text| B64.decode(text).ok())
            .ok_or_else(|| unopened("the note holds no encrypted key".to_owned()))?
    } else if let Some(sealer) = stores.sealer(note.kept) {
        sealer.unseal(&note.handle, &to).map_err(unopened)?
    } else {
        return Err(unopened(
            "this system has no such store (the folder comes from another kind of computer)"
                .to_owned(),
        ));
    };
    let pkcs8 = match &note.passphrase {
        None => sealed,
        Some(wrap) => {
            let Asking::Somebody(asker) = stores.asking_to_open() else {
                return Err(KeyError::NobodyToAsk);
            };
            let mut opened = None;
            for attempt in 0..TRIES {
                let Some(passphrase) = asker.ask(Ask::Open {
                    wrong: attempt > 0,
                    to: to.clone(),
                    impact,
                }) else {
                    return Err(KeyError::Declined(
                        "the passphrase for the fleet key wasn't given".to_owned(),
                    ));
                };
                match presence::unwrap(wrap, &passphrase, &sealed, &expected) {
                    Ok(pkcs8) => {
                        opened = Some(pkcs8);
                        break;
                    }
                    Err(presence::Unwrapped::Wrong) => {}
                    Err(presence::Unwrapped::Broken(reason)) => return Err(unopened(reason)),
                }
            }
            opened.ok_or_else(|| {
                KeyError::Declined("that isn't the passphrase for the fleet key".to_owned())
            })?
        }
    };
    let opened = Opened::software(pkcs8, Kept::in_store(note.kept), unopened)?;
    if opened.point != expected {
        return Err(other_key());
    }
    if asks && let Some(pkcs8) = &opened.pkcs8 {
        presence::remember(note_at, &expected, pkcs8, &to, impact);
    }
    Ok(opened)
}

/// Why a key was not put in a store.
enum Unsealed {
    /// No store took it: each one's reason.
    NoStore(Vec<String>),
    /// It must not be kept at all.
    Refused(KeyError),
}

/// Tries each sealing store for `secret`; the store and handle of the
/// first that takes it, or every store's reason for not taking it.
/// `asking` picks the stores that ask for the person, or the ones that
/// do not.
fn seal_with(
    stores: &dyn Stores,
    use_: KeyUse,
    pem: &Path,
    secret: &[u8],
    label: &str,
    asking: bool,
    reasons: &mut Vec<String>,
) -> Option<(Store, Handle)> {
    for sealer in stores.sealers(use_, pem) {
        if sealer.store().asks() != asking {
            continue;
        }
        match sealer.seal(secret, label) {
            // A store that asks is not asked to open what it just
            // sealed: that would put a second question to the person.
            Ok(handle) if asking => return Some((sealer.store(), handle)),
            Ok(handle) => {
                // Kept only if it comes back out as it went in.
                match sealer.unseal(&handle, USE) {
                    Ok(back) if back == secret => return Some((sealer.store(), handle)),
                    Ok(_) => reasons.push(format!(
                        "{} gave back something other than it was given",
                        sealer.store().name()
                    )),
                    Err(e) => reasons.push(e),
                }
                sealer.forget(&handle);
            }
            Err(e) => reasons.push(e),
        }
    }
    None
}

/// Asks the person to choose the passphrase a root key will be kept
/// with, until one is chosen that is taken ([`weak`]). `Ok(None)` is
/// their choice of none (an empty answer); an error, that they declined.
fn choose(asker: &dyn Asker, offered: bool, declined: &str) -> Result<Option<String>, KeyError> {
    let mut weak = None;
    for _ in 0..TRIES {
        let Some(passphrase) = asker.ask(Ask::Choose { offered, weak }) else {
            return Err(KeyError::Declined(declined.to_owned()));
        };
        if passphrase.is_empty() {
            return Ok(None);
        }
        match presence::weak(&passphrase) {
            None => return Ok(Some(passphrase)),
            why => weak = why,
        }
    }
    Err(KeyError::Declined(format!(
        "{declined}: none of those is one this device takes"
    )))
}

/// Puts the key `pkcs8` in the best store that takes it, and for the
/// root key behind its person first: a store that asks and is tied to
/// this program, else a passphrase the person chooses now, else
/// (`unasked`) unprotected or not at all.
fn seal_into(
    stores: &dyn Stores,
    use_: KeyUse,
    pem: &Path,
    pkcs8: &[u8],
    point: &[u8; 65],
    unasked: Unasked,
) -> Result<Note, Unsealed> {
    let label = label(use_, Some(point));
    let mut reasons = Vec::new();
    if use_ != KeyUse::Root {
        return match seal_with(stores, use_, pem, pkcs8, &label, false, &mut reasons) {
            Some((store, handle)) => Ok(Note::new(store, point, handle)),
            None => Err(Unsealed::NoStore(reasons)),
        };
    }
    if let Some((store, handle)) = seal_with(stores, use_, pem, pkcs8, &label, true, &mut reasons) {
        return Ok(Note::new(store, point, handle));
    }
    // The person may have answered already, before the key was fetched
    // ([`prepare_root`]).
    let ahead = presence::chosen_ahead(&note_path(pem));
    let passphrase = match stores.asking() {
        _ if ahead.is_some() => ahead.flatten(),
        Asking::Off => None,
        Asking::Nobody if unasked == Unasked::Refuse => {
            return Err(Unsealed::Refused(KeyError::Unasked));
        }
        Asking::Nobody => None,
        Asking::Somebody(asker) => {
            choose(&*asker, false, "no passphrase was chosen for the fleet key")
                .map_err(Unsealed::Refused)?
        }
    };
    let Some(passphrase) = passphrase else {
        return match seal_with(stores, use_, pem, pkcs8, &label, false, &mut reasons) {
            Some((store, handle)) => Ok(Note::new(store, point, handle)),
            None => Err(Unsealed::NoStore(reasons)),
        };
    };
    let (wrap, wrapped) = presence::wrap(&passphrase, pkcs8, point).map_err(|reason| {
        Unsealed::Refused(KeyError::Bad {
            path: pem.display().to_string(),
            reason,
        })
    })?;
    // The encrypted key goes to a store too where there is one, so that
    // a copy of the folder gives nothing to guess passphrases against.
    let mut note = match seal_with(stores, use_, pem, &wrapped, &label, false, &mut reasons) {
        Some((store, handle)) => Note::new(store, point, handle),
        None => Note::new(
            Store::Passphrase,
            point,
            Handle::from([("wrapped".to_owned(), B64.encode(&wrapped))]),
        ),
    };
    note.passphrase = Some(wrap);
    Ok(note)
}

/// What a store calls a key, where it shows names (a keyring, a
/// Keychain): what it is, and enough of its fingerprint to tell two
/// apart.
fn label(use_: KeyUse, point: Option<&[u8; 65]>) -> String {
    let what = match use_ {
        KeyUse::Device => "this device's key",
        KeyUse::Host => "this computer's host key",
        KeyUse::Root => "the fleet key",
    };
    match point {
        Some(point) => format!("Pace Remote: {what} ({})", &B64.encode(&point[1..])[..12]),
        // A key a store is about to make has no public half yet.
        None => format!("Pace Remote: {what}"),
    }
}

fn why(reasons: Vec<String>) -> Option<String> {
    (!System::files_only() && !reasons.is_empty()).then(|| reasons.join("; "))
}

/// The key at `pem`, where it is kept now: `None` when there is none. A
/// key still in a file is moved into a store if one will take it, with
/// the same public half, so nothing that names the key changes.
///
/// For a key that asks nobody. A root key is opened with
/// [`load_root_with_impact`], which says what for.
pub fn load(pem: &Path, use_: KeyUse) -> Result<Option<Opened>, KeyError> {
    load_in(&System, pem, use_)
}

/// [`load`], with these stores.
pub fn load_in(stores: &dyn Stores, pem: &Path, use_: KeyUse) -> Result<Option<Opened>, KeyError> {
    load_as(stores, pem, use_, Asked::To(USE, KeyImpact::Routine))
}

/// The root key at `pem`, opened to make the change `to`: what whatever
/// asks for its person tells them, in the system's dialog or beside the
/// passphrase field. It reads after "to", or after a Mac's "Pace Remote
/// is trying to": "remove studio from your fleet". `impact` says how it
/// asks (`Sensitive` always asks fresh and bypasses any active Admin
/// Unlock session).
pub fn load_root_with_impact(
    pem: &Path,
    to: &str,
    impact: KeyImpact,
) -> Result<Option<Opened>, KeyError> {
    load_root_in_with_impact(&System, pem, to, impact)
}

/// [`load_root_with_impact`] for a routine change, with these stores.
#[cfg(test)]
pub fn load_root_in(stores: &dyn Stores, pem: &Path, to: &str) -> Result<Option<Opened>, KeyError> {
    load_root_in_with_impact(stores, pem, to, KeyImpact::Routine)
}

/// [`load_root_with_impact`], with these stores.
pub fn load_root_in_with_impact(
    stores: &dyn Stores,
    pem: &Path,
    to: &str,
    impact: KeyImpact,
) -> Result<Option<Opened>, KeyError> {
    load_as(stores, pem, KeyUse::Root, Asked::To(to, impact))
}

/// The root key at `pem`, if it opens without a question to anyone: it
/// asks for nobody, or its person has it open for a change of theirs.
/// `None` when it would ask, as when there is none. For what a device
/// does by itself (noting its own address in the roster), which must
/// never be what puts a question on the screen. A key still in a file
/// is read where it is: moving it into a store is a question too.
pub fn load_root_unasked(pem: &Path) -> Result<Option<Opened>, KeyError> {
    load_root_unasked_in(&System, pem)
}

/// [`load_root_unasked`], with these stores.
pub fn load_root_unasked_in(stores: &dyn Stores, pem: &Path) -> Result<Option<Opened>, KeyError> {
    let note_at = note_path(pem);
    if !note_at.exists()
        && let Some(pkcs8) = read_pem(pem)?
    {
        return Opened::software(pkcs8, Kept::in_store(Store::File), |reason| KeyError::Bad {
            path: pem.display().to_string(),
            reason,
        })
        .map(Some);
    }
    match load_as(stores, pem, KeyUse::Root, Asked::Never) {
        Err(KeyError::NobodyToAsk) => Ok(None),
        other => other,
    }
}

fn load_as(
    stores: &dyn Stores,
    pem: &Path,
    use_: KeyUse,
    asked: Asked,
) -> Result<Option<Opened>, KeyError> {
    let note_at = note_path(pem);
    // Nothing to write: no lock. Whatever is at the key's name counts, a
    // link included, without following it.
    if fs::symlink_metadata(pem).is_err() {
        return match read_note(&note_at)? {
            Some(note) => open_note(stores, &note_at, &note, asked).map(Some),
            None => Ok(None),
        };
    }
    let _lock = lock(pem);
    settle(stores, pem, use_, asked)
}

/// With the lock held: the key at `pem` when a file is there, moved into
/// a store if one takes it.
fn settle(
    stores: &dyn Stores,
    pem: &Path,
    use_: KeyUse,
    asked: Asked,
) -> Result<Option<Opened>, KeyError> {
    let note_at = note_path(pem);
    let note = read_note(&note_at)?;
    let Some(pkcs8) = read_pem(pem)? else {
        // Another program moved it while this one waited.
        return match note {
            Some(note) => open_note(stores, &note_at, &note, asked).map(Some),
            None => Ok(None),
        };
    };
    let bad = |reason| KeyError::Bad {
        path: pem.display().to_string(),
        reason,
    };
    let in_file = Opened::software(pkcs8.clone(), Kept::in_store(Store::File), bad)?;
    if let Some(note) = note {
        // A move that was interrupted after the note was written: the
        // file goes. A file with another key is not this program's to
        // choose between.
        if note.point() != Some(in_file.point) {
            return Err(KeyError::Two {
                pem: pem.display().to_string(),
                note: note_at.display().to_string(),
            });
        }
        fs::remove_file(pem).map_err(io_err(pem))?;
        return Ok(Some(Opened {
            kept: Kept::in_store(note.kept),
            ..in_file
        }));
    }
    // A key that is already this device's is never refused for want of
    // someone to ask: it stays as it is until someone can be.
    match seal_into(stores, use_, pem, &pkcs8, &in_file.point, Unasked::Keep) {
        Ok(note) => {
            write_note(&note_at, &note)?;
            fs::remove_file(pem).map_err(io_err(pem))?;
            Ok(Some(Opened {
                kept: Kept::in_store(note.kept),
                ..in_file
            }))
        }
        Err(Unsealed::NoStore(reasons)) => Ok(Some(Opened {
            kept: Kept {
                store: Store::File,
                why: why(reasons),
            },
            ..in_file
        })),
        Err(Unsealed::Refused(e)) => Err(e),
    }
}

/// The key at `pem`, made if there is none: in hardware when the key may
/// stay there for good, sealed otherwise, in a file when no store will
/// have it.
pub fn load_or_create(pem: &Path, use_: KeyUse) -> Result<Opened, KeyError> {
    load_or_create_in(&System, pem, use_)
}

/// [`load_or_create`], with these stores.
pub fn load_or_create_in(
    stores: &dyn Stores,
    pem: &Path,
    use_: KeyUse,
) -> Result<Opened, KeyError> {
    let note_at = note_path(pem);
    if !pem.exists()
        && let Some(note) = read_note(&note_at)?
    {
        return open_note(stores, &note_at, &note, Asked::To(USE, KeyImpact::Routine));
    }
    if let Some(dir) = pem.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let _lock = lock(pem);
    if let Some(opened) = settle(stores, pem, use_, Asked::To(USE, KeyImpact::Routine))? {
        return Ok(opened);
    }
    let mut reasons = Vec::new();
    for holder in stores.holders(use_) {
        match holder.create(&label(use_, None)) {
            Ok((handle, point, signer)) => {
                let note = Note::new(holder.store(), &point, handle);
                if let Err(e) = write_note(&note_at, &note) {
                    holder.forget(&note.handle);
                    return Err(e);
                }
                return Ok(Opened {
                    signer,
                    point,
                    pkcs8: None,
                    kept: Kept::in_store(note.kept),
                    certificate: None,
                });
            }
            Err(e) => reasons.push(e),
        }
    }
    let pkcs8 = generate_pkcs8();
    let bad = |reason| KeyError::Bad {
        path: pem.display().to_string(),
        reason,
    };
    let made = Opened::software(pkcs8.clone(), Kept::in_store(Store::File), bad)?;
    keep(
        stores,
        pem,
        use_,
        &pkcs8,
        &made.point,
        Unasked::Keep,
        reasons,
    )
    .map(|kept| Opened { kept, ..made })
}

/// With the lock held and nothing kept at `pem`: keeps `pkcs8` there, in
/// a store or a private file.
fn keep(
    stores: &dyn Stores,
    pem: &Path,
    use_: KeyUse,
    pkcs8: &[u8],
    point: &[u8; 65],
    unasked: Unasked,
    mut reasons: Vec<String>,
) -> Result<Kept, KeyError> {
    match seal_into(stores, use_, pem, pkcs8, point, unasked) {
        Ok(note) => {
            write_note(&note_path(pem), &note)?;
            Ok(Kept::in_store(note.kept))
        }
        Err(Unsealed::NoStore(more)) => {
            reasons.extend(more);
            crate::identity::write_private(pem, pem_of(pkcs8).as_bytes()).map_err(io_err(pem))?;
            Ok(Kept {
                store: Store::File,
                why: why(reasons),
            })
        }
        Err(Unsealed::Refused(e)) => Err(e),
    }
}

/// Keeps the key `pkcs8` at `pem`, in place of whatever was there: a key
/// this device was handed (the root key from another admin device, a
/// host's key coming back from the system service). `unasked` says what
/// becomes of a root key that arrives where nobody can be asked how to
/// protect it.
pub fn save(pem: &Path, use_: KeyUse, pkcs8: &[u8], unasked: Unasked) -> Result<Kept, KeyError> {
    save_in(&System, pem, use_, pkcs8, unasked)
}

/// [`save`], with these stores.
pub fn save_in(
    stores: &dyn Stores,
    pem: &Path,
    use_: KeyUse,
    pkcs8: &[u8],
    unasked: Unasked,
) -> Result<Kept, KeyError> {
    let bad = |reason| KeyError::Bad {
        path: pem.display().to_string(),
        reason,
    };
    let point = Software::from_pkcs8(pkcs8).map_err(bad)?.point();
    if let Some(dir) = pem.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let _lock = lock(pem);
    let note_at = note_path(pem);
    let old_note = read_note(&note_at).ok().flatten();
    // The old key goes last, once the new one is kept and found by what
    // is on disk: on the only admin device it is the fleet's root key, and
    // a write that fails must leave it usable. Stopped between the steps,
    // both keys still exist, and the next load says so (`KeyError::Two`).
    let note = match seal_into(stores, use_, pem, pkcs8, &point, unasked) {
        Ok(note) => note,
        Err(Unsealed::NoStore(reasons)) => {
            let old_file = fs::read(pem).ok();
            write_pem(pem, pkcs8)?;
            if let Err(e) = remove_if_there(&note_at) {
                // The old note stays, so the file goes back to what
                // agrees with it.
                let _ = match old_file {
                    Some(old) => replace_private(pem, &old),
                    None => remove_if_there(pem),
                };
                return Err(e);
            }
            if let Some(old) = &old_note {
                forget_entry(stores, old);
            }
            return Ok(Kept {
                store: Store::File,
                why: why(reasons),
            });
        }
        Err(Unsealed::Refused(e)) => return Err(e),
    };
    if let Err(e) = write_note(&note_at, &note) {
        forget_entry(stores, &note);
        return Err(e);
    }
    if let Err(e) = remove_if_there(pem) {
        // The old file is still the key: the old note comes back with it.
        let back = match &old_note {
            Some(old) => write_note(&note_at, old),
            None => remove_if_there(&note_at),
        };
        if back.is_ok() {
            forget_entry(stores, &note);
        }
        return Err(e);
    }
    if let Some(old) = old_note.filter(|old| old.kept != note.kept || old.handle != note.handle) {
        forget_entry(stores, &old);
    }
    // A key kept afresh is opened afresh: by its person, next time.
    presence::done_at(&note_at);
    Ok(Kept::in_store(note.kept))
}

/// Writes `bytes` at `path` whole or not at all, private from the start,
/// in place of any file there.
fn replace_private(path: &Path, bytes: &[u8]) -> Result<(), KeyError> {
    let beside = path.with_extension("pem.new");
    let _ = fs::remove_file(&beside);
    crate::identity::write_private(&beside, bytes).map_err(io_err(&beside))?;
    fs::rename(&beside, path).map_err(|e| {
        let _ = fs::remove_file(&beside);
        io_err(path)(e)
    })
}

fn write_pem(pem: &Path, pkcs8: &[u8]) -> Result<(), KeyError> {
    replace_private(pem, pem_of(pkcs8).as_bytes())
}

fn remove_if_there(path: &Path) -> Result<(), KeyError> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(path)(e)),
        _ => Ok(()),
    }
}

/// Deletes what a store keeps for `note`.
fn forget_entry(stores: &dyn Stores, note: &Note) {
    if let Some(holder) = stores.holder(note.kept) {
        holder.forget(&note.handle);
    }
    if let Some(sealer) = stores.sealer(note.kept) {
        sealer.forget(&note.handle);
    }
}

/// Why a root key kept by this program now would wait for a passphrase
/// and not for the system's own question, on a system that has a store
/// which asks and is tied to the program ([`Store::tied`]): this copy of
/// Pace Remote is not signed with an identity the store keeps keys for,
/// or was not started at the screen. `None` where the system has no such
/// store, where it would take the key, and where keys are kept as files
/// on purpose. For telling the person, and for checking a signed build
/// on real hardware (`pace status`, `pace admin protect`).
pub fn why_no_system_asks() -> Option<String> {
    System
        .sealers(KeyUse::Root, Path::new("root-key.pem"))
        .iter()
        .find(|sealer| sealer.store().asks())
        .and_then(|sealer| sealer.ready().err())
}

/// What asks for the person before the root key at `pem` signs, without
/// opening it. `None` when no key is kept there.
pub fn presence_at(pem: &Path) -> Option<Presence> {
    if pem.exists() {
        return Some(Presence::Unasked);
    }
    Some(read_note(&note_path(pem)).ok()??.presence())
}

/// Whether the root key at `pem` can be opened now without a question
/// to the person: it asks for nobody, or the person opened it for the
/// change in progress. For telling what a device may do by itself, which
/// then opens the key with [`load_root_unasked`].
pub fn opens_unasked(pem: &Path) -> bool {
    let note_at = note_path(pem);
    match (presence_at(pem), read_note(&note_at)) {
        (Some(Presence::Unasked), _) => true,
        (Some(_), Ok(Some(note))) => note.point().is_some_and(|point| {
            presence::opened(&note_at, &point, None, KeyImpact::Routine).is_some()
        }),
        _ => false,
    }
}

/// Holds the root key `pkcs8`, just made here for a new fleet, for the
/// walk of creating that fleet (`presence::hold`). Ended by [`let_go`],
/// and by [`WALK`] at the latest.
pub fn hold_for_walk(pkcs8: &[u8]) -> Result<(), KeyError> {
    let key = Software::from_pkcs8(pkcs8).map_err(|reason| KeyError::Bad {
        path: "the fleet key".to_owned(),
        reason,
    })?;
    presence::hold(&key.point(), pkcs8);
    Ok(())
}

/// Gets this program ready to keep a root key that has not arrived yet,
/// behind its person, or says it cannot. For a device offered the
/// fleet's key (Make Admin on an admin device), before it goes to fetch
/// it:
///
/// - where the system has a store that asks for the person, is tied to
///   this program ([`Store::tied`]) and can ask from here, nothing more
///   is needed;
/// - where this program can ask, it asks now for the passphrase the key
///   will be kept with, so that the person has answered before the key
///   leaves the other device, and a person who declines has changed
///   nothing;
/// - a program that can ask nobody is told so ([`KeyError::Unasked`]) and
///   fetches nothing: the offer stays for a program that can ask.
///
/// Always ready where keys are kept as files on purpose.
pub fn prepare_root(pem: &Path) -> Result<(), KeyError> {
    prepare_root_in(&System, pem)
}

/// [`prepare_root`], with these stores.
pub fn prepare_root_in(stores: &dyn Stores, pem: &Path) -> Result<(), KeyError> {
    prepare_with(stores, pem, true)
}

/// [`prepare_root`] for a root key about to be made here, for a new fleet:
/// the person answers before anything is written, so one who cancels has
/// made nothing. A program that can ask nobody goes on, and the key is
/// kept as [`Unasked::Keep`] says.
pub fn prepare_new_root(pem: &Path) -> Result<(), KeyError> {
    prepare_new_root_in(&System, pem)
}

/// [`prepare_new_root`], with these stores.
pub fn prepare_new_root_in(stores: &dyn Stores, pem: &Path) -> Result<(), KeyError> {
    match prepare_with(stores, pem, false) {
        Err(KeyError::Unasked) => Ok(()),
        other => other,
    }
}

fn prepare_with(stores: &dyn Stores, pem: &Path, offered: bool) -> Result<(), KeyError> {
    let asking = stores.asking();
    if matches!(asking, Asking::Off) {
        return Ok(());
    }
    if stores
        .sealers(KeyUse::Root, pem)
        .iter()
        .any(|sealer| sealer.store().asks() && sealer.ready().is_ok())
    {
        return Ok(());
    }
    match asking {
        Asking::Somebody(asker) => {
            let declined = if offered {
                "no passphrase was chosen for the fleet key, so it wasn't taken"
            } else {
                "no passphrase was chosen for the fleet key, so no fleet was created"
            };
            let passphrase = choose(&*asker, offered, declined)?;
            presence::choose_ahead(&note_path(pem), passphrase);
            Ok(())
        }
        _ => Err(KeyError::Unasked),
    }
}

/// Keeps the root key at `pem` again, behind its person afresh: the
/// store that asks for this program alone if there is one now, or a
/// passphrase chosen now. The key is opened first, which asks for it as
/// it is kept today. For a key that was kept where nobody could be
/// asked, and for changing a passphrase.
pub fn protect(pem: &Path) -> Result<Kept, KeyError> {
    protect_in(&System, pem)
}

/// [`protect`], with these stores.
pub fn protect_in(stores: &dyn Stores, pem: &Path) -> Result<Kept, KeyError> {
    // A key still in a plain file is read as it is: loading would move it
    // into a store, asking its person, and saving it here would ask again.
    let in_file = if note_path(pem).exists() {
        None
    } else {
        read_pem(pem)?
    };
    let pkcs8 = match in_file {
        Some(pkcs8) => Arc::new(pkcs8),
        None => load_root_in_with_impact(stores, pem, PROTECT, KeyImpact::Sensitive)?
            .ok_or_else(|| KeyError::Bad {
                path: pem.display().to_string(),
                reason: "no key is kept here".to_owned(),
            })?
            .pkcs8
            .ok_or(KeyError::NobodyToAsk)?,
    };
    save_in(stores, pem, KeyUse::Root, &pkcs8, Unasked::Keep)
}

/// What `pace admin protect` opens the root key for.
const PROTECT: &str = "change how this device keeps your fleet's key";

/// Takes the key at `pem` out of its store and leaves it as a private
/// file there, as it was before stores: for moving a host's key between
/// this computer's accounts, where the store that sealed it is one the
/// other account cannot open. Whoever loads the file next seals it
/// again, for themselves. Returns whether there was a key in a store.
pub fn to_file(pem: &Path) -> Result<bool, KeyError> {
    let note_at = note_path(pem);
    let _lock = lock(pem);
    let Some(note) = read_note(&note_at)? else {
        return Ok(false);
    };
    let opened = open_note(&System, &note_at, &note, Asked::To(USE, KeyImpact::Routine))?;
    let pkcs8 = opened.pkcs8.ok_or_else(|| KeyError::Unopened {
        note: note_at.display().to_string(),
        store: note.kept,
        reason: "it is held there and can't be read out".to_owned(),
        advice: "This key can't move to another account".to_owned(),
    })?;
    if !pem.exists() {
        write_pem(pem, &pkcs8)?;
    }
    // The note goes before the store's entry: a file beside a note counts
    // as a move that was interrupted and is deleted, so a note whose entry
    // was already gone would take the last copy of the key with it.
    fs::remove_file(&note_at).map_err(io_err(&note_at))?;
    if let Some(sealer) = System.sealer(note.kept) {
        sealer.forget(&note.handle);
    }
    Ok(true)
}

/// Whether a key is kept at `pem`, in a file or by a note, without
/// opening it.
pub fn exists(pem: &Path) -> bool {
    pem.exists() || note_path(pem).exists()
}

/// The public half of the key at `pem`, as an uncompressed point, without
/// opening its store: nothing is asked of a TPM, a keyring or a person.
pub fn public_at(pem: &Path) -> Option<[u8; 65]> {
    if let Ok(Some(der)) = read_pem(pem) {
        return Software::from_pkcs8(&der).ok().map(|k| k.point());
    }
    read_note(&note_path(pem)).ok()??.point()
}

/// Where the key at `pem` is kept, without opening it. `None` when there
/// is no key.
pub fn kept_at(pem: &Path) -> Option<Store> {
    if pem.exists() {
        return Some(Store::File);
    }
    Some(read_note(&note_path(pem)).ok()??.kept)
}

/// Remembers a held key's certificate beside it, so the next start asks
/// the hardware for no signature. Nothing for a key that is not held.
pub fn keep_certificate(pem: &Path, der: &[u8]) {
    let note_at = note_path(pem);
    if let Ok(Some(mut note)) = read_note(&note_at)
        && note.kept.held()
        && note.certificate.is_none()
    {
        note.certificate = Some(B64.encode(der));
        let _ = write_note(&note_at, &note);
    }
}

/// Removes the key at `pem` from wherever it is kept: its file, its note,
/// and what a store holds for it. For a key that is no longer this
/// device's (it was handed to the system service, the fleet replaced it).
pub fn forget(pem: &Path) -> Result<(), KeyError> {
    let _lock = lock(pem);
    forget_in(&System, pem)
}

fn forget_in(stores: &dyn Stores, pem: &Path) -> Result<(), KeyError> {
    let note_at = note_path(pem);
    if let Ok(Some(note)) = read_note(&note_at) {
        forget_entry(stores, &note);
    }
    remove_if_there(&note_at)?;
    remove_if_there(pem)
}

/// Moves the key at `pem` to `to` (another name or folder for its file),
/// still kept where it was: its file if it has one, and the note of
/// where it is kept. For a device that leaves its fleet, whose old key is
/// set aside rather than deleted.
pub fn move_to(pem: &Path, to: &Path) -> io::Result<()> {
    let _lock = lock(pem);
    for (from, to) in [
        (pem.to_path_buf(), to.to_path_buf()),
        (note_path(pem), note_path(to)),
    ] {
        if from.exists() {
            fs::rename(&from, &to)?;
        }
    }
    Ok(())
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Opened({:?})", self.kept.store)
    }
}

/// Random bytes from the system, as hex: a name for something kept in a
/// store.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "ios", windows))]
pub(crate) fn random_name() -> String {
    use ring::rand::SecureRandom;
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .expect("the system's random source works");
    hex::encode(bytes)
}

#[cfg(test)]
mod tests;
