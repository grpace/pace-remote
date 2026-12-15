//! Windows' own places for keys.
//!
//! - **Held** ([`KeyStore`]): a P-256 key made by a key storage provider
//!   and marked never to be exported. The Platform Crypto Provider makes
//!   it in the computer's TPM, where it signs and from where nothing
//!   reads it; where there is no TPM, Microsoft's software provider keeps
//!   it encrypted for the account and refuses to give it out. The note in
//!   the device's folder holds the key's name.
//! - **Sealed** ([`DataProtection`]): the key's bytes encrypted by
//!   Windows data protection, for the account (only programs running as
//!   it, on this computer, can open them) or for the computer (any
//!   program on it can, so the file's access list is what keeps others
//!   out: a host's key in the folder its service and its owner share).
//!
//! Windows Hello keeps no key here. It finds a key by a name, for
//! whichever program asks, and its prompt says nothing of what the
//! signature is for: a program running as the owner could have the person
//! answer Windows' real prompt and be given the key. Nothing Windows
//! offers a desktop program ties a Hello key to that program in a way
//! another program of the same account cannot get around, so the root key
//! waits for a passphrase here, sealed by data protection.

use super::{Handle, Holder, Made, Sealer, Signer, Store};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, CERT_KEY_SPEC, CRYPT_INTEGER_BLOB,
            CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
            CryptUnprotectData, MS_KEY_STORAGE_PROVIDER, MS_PLATFORM_CRYPTO_PROVIDER,
            NCRYPT_EXPORT_POLICY_PROPERTY, NCRYPT_FLAGS, NCRYPT_HANDLE, NCRYPT_KEY_HANDLE,
            NCRYPT_PROV_HANDLE, NCRYPT_SILENT_FLAG, NCryptCreatePersistedKey, NCryptDeleteKey,
            NCryptEnumKeys, NCryptExportKey, NCryptFinalizeKey, NCryptFreeBuffer, NCryptFreeObject,
            NCryptKeyName, NCryptOpenKey, NCryptOpenStorageProvider, NCryptSetProperty,
            NCryptSignHash,
        },
    },
    core::{HSTRING, PCWSTR},
};

/// A key storage provider as a store.
pub(super) struct KeyStore {
    provider: PCWSTR,
    store: Store,
}

impl KeyStore {
    /// The computer's TPM.
    pub fn platform() -> Self {
        Self {
            provider: MS_PLATFORM_CRYPTO_PROVIDER,
            store: Store::PlatformCrypto,
        }
    }

    /// Microsoft's software provider.
    pub fn software() -> Self {
        Self {
            provider: MS_KEY_STORAGE_PROVIDER,
            store: Store::KeyStorage,
        }
    }

    fn open_provider(&self) -> Result<Provider, String> {
        let mut provider = NCRYPT_PROV_HANDLE::default();
        // SAFETY: an out-handle and a constant name.
        unsafe { NCryptOpenStorageProvider(&mut provider, self.provider, 0) }.map_err(|e| {
            match self.store {
                Store::PlatformCrypto => {
                    format!("this computer has no TPM that Windows can keep keys in ({e})")
                }
                _ => format!("Windows' key store can't be opened ({e})"),
            }
        })?;
        Ok(Provider(provider))
    }

    /// Which store this is.
    pub fn kind(&self) -> Store {
        self.store
    }

    /// Every key of Pace Remote's this provider keeps for the account, by
    /// its name.
    pub fn list(&self) -> Result<Vec<(Handle, String)>, String> {
        let provider = match self.open_provider() {
            Ok(p) => p,
            // No TPM: nothing kept there.
            Err(_) if self.store == Store::PlatformCrypto => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut out = Vec::new();
        let mut state: *mut std::ffi::c_void = std::ptr::null_mut();
        loop {
            let mut name: *mut NCryptKeyName = std::ptr::null_mut();
            // SAFETY: a live provider and out-pointers; each name the call
            // gives is read, then freed with NCryptFreeBuffer.
            let more = unsafe {
                NCryptEnumKeys(provider.0, None, &mut name, &mut state, NCRYPT_SILENT_FLAG)
            };
            if more.is_err() || name.is_null() {
                break;
            }
            // SAFETY: the provider filled `name`, a valid NCryptKeyName
            // whose pszName is a NUL-terminated string.
            let key = unsafe { (*name).pszName.to_string() }.unwrap_or_default();
            // SAFETY: a buffer the provider allocated, freed once.
            let _ = unsafe { NCryptFreeBuffer(name.cast()) };
            if key.starts_with("PaceRemote-") {
                out.push((Handle::from([("name".to_owned(), key.clone())]), key));
            }
        }
        if !state.is_null() {
            // SAFETY: the enumeration state the provider allocated, freed once.
            let _ = unsafe { NCryptFreeBuffer(state) };
        }
        Ok(out)
    }

    fn what(&self) -> &'static str {
        match self.store {
            Store::PlatformCrypto => "the computer's TPM",
            _ => "Windows' key store",
        }
    }
}

struct Provider(NCRYPT_PROV_HANDLE);

impl Drop for Provider {
    fn drop(&mut self) {
        // SAFETY: the handle this value owns, freed once.
        let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(self.0.0)) };
    }
}

/// A key in a provider, open. The key is declared first so that it is
/// let go before its provider.
struct Kept {
    key: NCRYPT_KEY_HANDLE,
    _provider: Provider,
}

// SAFETY: key storage provider handles may be used from any thread; a
// signature takes no exclusive access to the key.
unsafe impl Send for Kept {}
// SAFETY: as above.
unsafe impl Sync for Kept {}

impl Drop for Kept {
    fn drop(&mut self) {
        // SAFETY: the handle this value owns, freed once.
        let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(self.key.0)) };
    }
}

impl Kept {
    /// The public half: the provider's own word for it.
    fn point(&self) -> Result<[u8; 65], String> {
        // A BCRYPT_ECCKEY_BLOB: a magic word, the size of a coordinate,
        // then X and Y.
        let mut blob = [0u8; 72];
        let mut len = 0u32;
        // SAFETY: a live key, a constant blob type, and a buffer with
        // its length.
        unsafe {
            NCryptExportKey(
                self.key,
                None,
                BCRYPT_ECCPUBLIC_BLOB,
                None,
                Some(&mut blob),
                &mut len,
                NCRYPT_FLAGS(0),
            )
        }
        .map_err(|e| format!("the key's public half couldn't be read ({e})"))?;
        if len != 72 || blob[4..8] != 32u32.to_le_bytes() {
            return Err("the key isn't a P-256 key".to_owned());
        }
        let mut point = [0u8; 65];
        point[0] = 4;
        point[1..].copy_from_slice(&blob[8..]);
        Ok(point)
    }
}

impl Signer for Kept {
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String> {
        let digest: [u8; 32] = Sha256::digest(message).into();
        let mut signature = [0u8; 64];
        let mut len = 0u32;
        // SAFETY: a live key, the digest, and a buffer with its length.
        // Silent: a key of this program's never puts up a dialog.
        unsafe {
            NCryptSignHash(
                self.key,
                None,
                &digest,
                Some(&mut signature),
                &mut len,
                NCRYPT_SILENT_FLAG,
            )
        }
        .map_err(|e| format!("Windows wouldn't sign with the key ({e})"))?;
        if len != 64 {
            return Err("the signature isn't a P-256 signature".to_owned());
        }
        Ok(signature)
    }
}

fn name_of(handle: &Handle) -> Result<HSTRING, String> {
    handle
        .get("name")
        .map(HSTRING::from)
        .ok_or_else(|| "the note doesn't name the key".to_owned())
}

impl Holder for KeyStore {
    fn store(&self) -> Store {
        self.store
    }

    fn create(&self, _label: &str) -> Result<Made, String> {
        let provider = self.open_provider()?;
        let name = format!("PaceRemote-{}", super::random_name());
        let mut key = NCRYPT_KEY_HANDLE::default();
        // SAFETY: a live provider, an out-handle, and names that live
        // through the call.
        unsafe {
            NCryptCreatePersistedKey(
                provider.0,
                &mut key,
                BCRYPT_ECDSA_P256_ALGORITHM,
                &HSTRING::from(&name),
                CERT_KEY_SPEC(0),
                NCRYPT_FLAGS(0),
            )
        }
        .map_err(|e| format!("{} wouldn't make a key ({e})", self.what()))?;
        let kept = Kept {
            key,
            _provider: provider,
        };
        // Never exported, in any form. (The TPM's provider knows no
        // other way and may not take the property: its answer is not
        // waited on.)
        // SAFETY: a live key, a constant name, and four bytes.
        let policy = unsafe {
            NCryptSetProperty(
                NCRYPT_HANDLE(key.0),
                NCRYPT_EXPORT_POLICY_PROPERTY,
                &0u32.to_le_bytes(),
                NCRYPT_FLAGS(0),
            )
        };
        if let Err(e) = policy
            && self.store == Store::KeyStorage
        {
            // SAFETY: a key that was never finished is deleted, not kept.
            let _ = unsafe { NCryptDeleteKey(key, 0) };
            std::mem::forget(kept);
            return Err(format!(
                "Windows' key store wouldn't mark the key unexportable ({e})"
            ));
        }
        // SAFETY: a live key being made.
        unsafe { NCryptFinalizeKey(key, NCRYPT_SILENT_FLAG) }
            .map_err(|e| format!("{} wouldn't keep the key ({e})", self.what()))?;
        let point = kept.point()?;
        Ok((
            Handle::from([("name".to_owned(), name)]),
            point,
            Arc::new(kept),
        ))
    }

    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String> {
        let provider = self.open_provider()?;
        let mut key = NCRYPT_KEY_HANDLE::default();
        // SAFETY: a live provider, an out-handle, and a name that lives
        // through the call.
        unsafe {
            NCryptOpenKey(
                provider.0,
                &mut key,
                &name_of(handle)?,
                CERT_KEY_SPEC(0),
                NCRYPT_SILENT_FLAG,
            )
        }
        .map_err(|e| {
            format!(
                "{} has no such key for this account (the folder comes from another computer \
                 or account, or the TPM was cleared) ({e})",
                self.what()
            )
        })?;
        let kept = Kept {
            key,
            _provider: provider,
        };
        Ok((kept.point()?, Arc::new(kept)))
    }

    fn forget(&self, handle: &Handle) {
        let (Ok(provider), Ok(name)) = (self.open_provider(), name_of(handle)) else {
            return;
        };
        let mut key = NCRYPT_KEY_HANDLE::default();
        // SAFETY: as in `open`. Deleting a key frees its handle.
        unsafe {
            if NCryptOpenKey(
                provider.0,
                &mut key,
                &name,
                CERT_KEY_SPEC(0),
                NCRYPT_SILENT_FLAG,
            )
            .is_ok()
            {
                let _ = NCryptDeleteKey(key, 0);
            }
        }
    }
}

/// Windows data protection, for the account or for the computer.
pub(super) struct DataProtection {
    machine: bool,
}

impl DataProtection {
    pub fn user() -> Self {
        Self { machine: false }
    }

    pub fn machine() -> Self {
        Self { machine: true }
    }
}

/// Runs one of data protection's two calls and takes what it made.
fn protected(
    call: impl FnOnce(*const CRYPT_INTEGER_BLOB, *mut CRYPT_INTEGER_BLOB) -> windows::core::Result<()>,
    input: &[u8],
) -> windows::core::Result<Vec<u8>> {
    let given = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut made = CRYPT_INTEGER_BLOB::default();
    call(&given, &mut made)?;
    // SAFETY: the call succeeded, so `made` is a buffer of that length
    // which Windows allocated and this frees once, after copying it.
    unsafe {
        let bytes = std::slice::from_raw_parts(made.pbData, made.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(made.pbData.cast())));
        Ok(bytes)
    }
}

impl Sealer for DataProtection {
    fn store(&self) -> Store {
        if self.machine {
            Store::DataProtectionMachine
        } else {
            Store::DataProtection
        }
    }

    fn seal(&self, secret: &[u8], _label: &str) -> Result<Handle, String> {
        let flags = CRYPTPROTECT_UI_FORBIDDEN
            | if self.machine {
                CRYPTPROTECT_LOCAL_MACHINE
            } else {
                0
            };
        let sealed = protected(
            // SAFETY: both blobs live through the call; nothing optional
            // is given.
            |given, made| unsafe {
                CryptProtectData(given, PCWSTR::null(), None, None, None, flags, made)
            },
            secret,
        )
        .map_err(|e| format!("Windows wouldn't protect the key ({e})"))?;
        Ok(Handle::from([("sealed".to_owned(), B64.encode(sealed))]))
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        let sealed = handle
            .get("sealed")
            .and_then(|text| B64.decode(text).ok())
            .ok_or_else(|| "the note holds no protected key".to_owned())?;
        protected(
            // SAFETY: as in `seal`.
            |given, made| unsafe {
                CryptUnprotectData(
                    given,
                    None,
                    None,
                    None,
                    None,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    made,
                )
            },
            &sealed,
        )
        .map_err(|e| {
            format!(
                "Windows wouldn't open the protected key: it was protected for another account or \
                 on another computer ({e})"
            )
        })
    }
}
