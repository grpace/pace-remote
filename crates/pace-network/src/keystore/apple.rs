//! The Secure Enclave and the Keychain, on a Mac, an iPhone and an iPad.
//!
//! The Secure Enclave makes P-256 keys that sign and decrypt inside it and
//! never come out. A key it makes is handed back as a blob only this
//! device's enclave can use, which the note in the device's folder holds
//! (`keystore::Handle`): it is the same blob CryptoKit calls a Secure
//! Enclave key's `dataRepresentation`, read here through the Security
//! framework's key attributes. Nothing is added to the Keychain for it,
//! which is what lets a program with no entitlements use the enclave at
//! all: a key kept in the Keychain by the enclave needs an application
//! identifier, which a command-line program does not have.
//!
//! - **Held** ([`Enclave`] as a `Holder`): a signing key the enclave
//!   makes.
//! - **Sealed** ([`Enclave`] as a `Sealer`): the secret encrypted to an
//!   enclave key made for it (ECIES, X9.63 SHA-256, AES-GCM), which only
//!   the enclave can undo.
//! - **The Keychain** ([`Keychain`]): a generic password item, where
//!   there is no enclave (an Intel Mac without a T2 chip, the iOS
//!   simulator). It can ask the person to allow the program, so only keys
//!   a person is there for go in it.
//! - **The Keychain, asking** ([`KeychainPresence`], macOS): an item in
//!   the data protection keychain that is read only with the person
//!   (Touch ID, or the account's password; the Secure Enclave holds the
//!   item's key on a Mac that has one). For the fleet's root key. The
//!   data protection keychain keeps an item for the access group of the
//!   program that added it, which comes from that program's signature:
//!   no other developer's program, and no unsigned one, can find the
//!   item, raise its dialog or choose the dialog's words. Only a copy of
//!   Pace Remote signed with an application identifier has that keychain
//!   at all (`packaging/README.md`, "Signatures"); any other is told so
//!   and keeps the root key behind a passphrase instead.
//!
//! An enclave key can be used once the device has been unlocked since it
//! started, and only through the token daemon that made it: the system's
//! for a launch daemon, a person's for whatever runs in their session,
//! root under `sudo` included. So a Mac's system service seals nothing
//! ([`super::System::sealing_stores`]). An enclave blob is useless on any
//! other device, so it needs no protection from a backup.
//!
//! A Keychain item goes to the **data protection keychain**, marked for
//! this device only and not synchronized, which keeps it out of iCloud
//! Keychain and out of any backup that moves to another device. A phone
//! has no other. A Mac also has its older **file keychain**, which takes
//! neither mark: a Mac program without the entitlement the data protection
//! keychain asks for, and root (which has no signed-in account's keys to
//! open it with), use that. iCloud does not synchronize a file keychain,
//! but a Time Machine backup holds the file, encrypted with the account's
//! password. A host's key is not offered to the Keychain
//! ([`super::KeyUse::attended`]).

use super::{Handle, Holder, Made, Sealer, Signer, Store};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use core_foundation::{
    base::{CFType, TCFType, kCFAllocatorDefault},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    error::{CFError, CFErrorRef},
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use security_framework_sys::{
    access_control::{
        SecAccessControlCreateWithFlags, kSecAccessControlPrivateKeyUsage,
        kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    },
    base::SecKeyRef,
    item::{
        kSecAttrAccessControl, kSecAttrAccount, kSecAttrIsPermanent, kSecAttrKeyClass,
        kSecAttrKeyClassPrivate, kSecAttrKeySizeInBits, kSecAttrKeyType,
        kSecAttrKeyTypeECSECPrimeRandom, kSecAttrLabel, kSecAttrService, kSecAttrSynchronizable,
        kSecAttrTokenID, kSecAttrTokenIDSecureEnclave, kSecClass, kSecClassGenericPassword,
        kSecPrivateKeyAttrs, kSecReturnData, kSecValueData,
    },
    key::{
        SecKeyCopyAttributes, SecKeyCopyExternalRepresentation, SecKeyCopyPublicKey,
        SecKeyCreateDecryptedData, SecKeyCreateEncryptedData, SecKeyCreateRandomKey,
        SecKeyCreateSignature, SecKeyCreateWithData,
        kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
        kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM,
    },
    keychain_item::{SecItemAdd, SecItemCopyMatching, SecItemDelete},
};
use std::{ptr, sync::Arc};

/// The attribute a Secure Enclave key's blob is found under ("token
/// object ID"). The Security framework names it in a header it does not
/// publish; CryptoKit gives the same bytes as `dataRepresentation`.
const TOKEN_OBJECT: &str = "toid";

/// The service the Keychain lists these items under.
const SERVICE: &str = "Pace Remote";

/// An enclave key, or its public half.
struct Key(SecKeyRef);

// SAFETY: a SecKey is immutable once made and the Security framework
// allows its use from any thread.
unsafe impl Send for Key {}
// SAFETY: as above; signing takes no exclusive access.
unsafe impl Sync for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the one reference this value owns, released once.
        unsafe { core_foundation::base::CFRelease(self.0.cast()) };
    }
}

fn string(text: CFStringRef) -> CFString {
    // SAFETY: a constant the framework owns for the life of the program.
    unsafe { CFString::wrap_under_get_rule(text) }
}

/// What a failed call said, for the person: the framework's words and
/// its number.
fn said(what: &str, error: CFErrorRef) -> String {
    if error.is_null() {
        return format!("the Secure Enclave wouldn't {what}");
    }
    // SAFETY: an error the call just made and handed over to release.
    let error = unsafe { CFError::wrap_under_create_rule(error) };
    format!(
        "the Secure Enclave wouldn't {what}: {} ({})",
        error.description(),
        error.code()
    )
}

/// The dialog's words for a key that asks: a LocalAuthentication context
/// whose reason says what is being signed, where macOS otherwise names
/// only the program.
#[cfg(target_os = "macos")]
mod dialog {
    use core_foundation::{
        base::{CFType, TCFType},
        string::CFString,
    };
    use std::ffi::{c_char, c_void};

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        pub static kSecUseAuthenticationContext: core_foundation::string::CFStringRef;
    }

    /// A context whose dialog says it is trying to `reason`. `None` if the
    /// framework has no such class: the system's plain dialog then asks.
    pub fn context(reason: &str) -> Option<CFType> {
        type New = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
        type Set = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void);
        let reason = CFString::new(reason);
        // SAFETY: the class and selectors are named by constant C strings.
        // `objc_msgSend` is called through the exact signature of each
        // method (`+new`, `-setLocalizedReason:`), as it must be on arm64.
        // `+new` hands over one reference, which `CFType` then owns: an
        // Objective-C object is a CoreFoundation type for retain and
        // release. The string outlives the call, which copies it.
        unsafe {
            let class = objc_getClass(c"LAContext".as_ptr());
            if class.is_null() {
                return None;
            }
            let send = objc_msgSend as *const ();
            let new: New = std::mem::transmute(send);
            let context = new(class, sel_registerName(c"new".as_ptr()));
            if context.is_null() {
                return None;
            }
            let set: Set = std::mem::transmute(send);
            set(
                context,
                sel_registerName(c"setLocalizedReason:".as_ptr()),
                reason.as_concrete_TypeRef().cast(),
            );
            Some(CFType::wrap_under_create_rule(context.cast_const()))
        }
    }
}

/// The enclave key for the blob `blob`.
fn open(blob: &[u8]) -> Result<Key, String> {
    open_saying(blob, None)
}

/// [`open`], for a key that asks: `context` is what its dialog says.
fn open_saying(
    blob: &[u8],
    context: Option<&core_foundation::base::CFType>,
) -> Result<Key, String> {
    let data = CFData::from_buffer(blob);
    // SAFETY (each `unsafe` below): reads of constants the Security
    // framework owns for the life of the program.
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut pairs = vec![
        (
            string(unsafe { kSecAttrKeyType }),
            string(unsafe { kSecAttrKeyTypeECSECPrimeRandom }).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrKeyClass }),
            string(unsafe { kSecAttrKeyClassPrivate }).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrTokenID }),
            string(unsafe { kSecAttrTokenIDSecureEnclave }).as_CFType(),
        ),
        (CFString::new(TOKEN_OBJECT), data.as_CFType()),
    ];
    #[cfg(target_os = "macos")]
    if let Some(context) = context {
        // SAFETY: a constant the framework owns for the life of the program.
        let key = string(unsafe { dialog::kSecUseAuthenticationContext });
        pairs.push((key, context.clone()));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = context;
    let attributes = CFDictionary::from_CFType_pairs(&pairs);
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: live CoreFoundation objects and an out-pointer for the
    // error; the key that comes back is this function's to own.
    let key = unsafe {
        SecKeyCreateWithData(
            data.as_concrete_TypeRef(),
            attributes.as_concrete_TypeRef(),
            &mut error,
        )
    };
    if key.is_null() {
        return Err(said(
            "open the key (it was made on another device, or this one was erased since)",
            error,
        ));
    }
    Ok(Key(key))
}

/// A new enclave key, which the program uses by itself once the device
/// has been unlocked: itself, and the blob that finds it again.
fn make() -> Result<(Key, Vec<u8>), String> {
    // SAFETY: constants the framework owns.
    let (protection, flags) = unsafe {
        (
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecAccessControlPrivateKeyUsage,
        )
    };
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: a constant, flags, and an out-pointer for the error.
    let access = unsafe {
        SecAccessControlCreateWithFlags(kCFAllocatorDefault, protection.cast(), flags, &mut error)
    };
    if access.is_null() {
        return Err(said("set who may use a key", error));
    }
    // SAFETY: the object just made, owned from here.
    let access = unsafe { CFType::wrap_under_create_rule(access.cast()) };
    // SAFETY (each `unsafe` below): reads of constants the Security
    // framework owns for the life of the program.
    let private = CFDictionary::from_CFType_pairs(&[
        (
            string(unsafe { kSecAttrIsPermanent }),
            CFBoolean::false_value().as_CFType(),
        ),
        (string(unsafe { kSecAttrAccessControl }), access),
    ]);
    let parameters = CFDictionary::from_CFType_pairs(&[
        (
            string(unsafe { kSecAttrKeyType }),
            string(unsafe { kSecAttrKeyTypeECSECPrimeRandom }).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrKeySizeInBits }),
            CFNumber::from(256i32).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrTokenID }),
            string(unsafe { kSecAttrTokenIDSecureEnclave }).as_CFType(),
        ),
        (string(unsafe { kSecPrivateKeyAttrs }), private.as_CFType()),
    ]);
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: a live dictionary and an out-pointer for the error.
    let key = unsafe { SecKeyCreateRandomKey(parameters.as_concrete_TypeRef(), &mut error) };
    if key.is_null() {
        return Err(said(
            "make a key (this device may have no Secure Enclave)",
            error,
        ));
    }
    let key = Key(key);
    // SAFETY: a live key; the dictionary that comes back is owned here.
    let attributes = unsafe { SecKeyCopyAttributes(key.0) };
    if attributes.is_null() {
        return Err("the Secure Enclave made a key and wouldn't describe it".to_owned());
    }
    // SAFETY: the dictionary just copied, with CoreFoundation keys and
    // values.
    let attributes: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(attributes) };
    let blob = attributes
        .find(CFString::new(TOKEN_OBJECT))
        .and_then(|value| value.downcast::<CFData>())
        .map(|data| data.bytes().to_vec())
        .ok_or_else(|| {
            "the Secure Enclave made a key and gave no way to find it again".to_owned()
        })?;
    Ok((key, blob))
}

/// A key's public half.
fn public(key: &Key) -> Result<Key, String> {
    // SAFETY: a live key; the key that comes back is owned here.
    let public = unsafe { SecKeyCopyPublicKey(key.0) };
    if public.is_null() {
        return Err("the Secure Enclave gave no public key".to_owned());
    }
    Ok(Key(public))
}

/// A key's public half as an uncompressed point.
fn point(key: &Key) -> Result<[u8; 65], String> {
    let public = public(key)?;
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: a live key and an out-pointer for the error.
    let data = unsafe { SecKeyCopyExternalRepresentation(public.0, &mut error) };
    if data.is_null() {
        return Err(said("give a public key", error));
    }
    // SAFETY: the data just copied, owned here.
    let data = unsafe { CFData::wrap_under_create_rule(data) };
    data.bytes()
        .try_into()
        .map_err(|_| "the Secure Enclave's key isn't a P-256 key".to_owned())
}

impl Signer for Key {
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String> {
        let message = CFData::from_buffer(message);
        let mut error: CFErrorRef = ptr::null_mut();
        // SAFETY: a live key, a constant, live data and an out-pointer
        // for the error.
        let signature = unsafe {
            SecKeyCreateSignature(
                self.0,
                kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
                message.as_concrete_TypeRef(),
                &mut error,
            )
        };
        if signature.is_null() {
            return Err(said("sign", error));
        }
        // SAFETY: the data just made, owned here.
        let signature = unsafe { CFData::wrap_under_create_rule(signature) };
        crate::identity::fixed_signature(signature.bytes())
            .ok_or_else(|| "the Secure Enclave's signature isn't a P-256 signature".to_owned())
    }
}

fn part(handle: &Handle, name: &str) -> Result<Vec<u8>, String> {
    handle
        .get(name)
        .and_then(|text| B64.decode(text).ok())
        .ok_or_else(|| format!("the note has no {name}"))
}

/// Encrypts `secret` to a new enclave key.
fn seal(secret: &[u8]) -> Result<Handle, String> {
    let (key, blob) = make()?;
    let public = public(&key)?;
    let plain = CFData::from_buffer(secret);
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: a live key, a constant, live data and an out-pointer.
    let sealed = unsafe {
        SecKeyCreateEncryptedData(
            public.0,
            kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM,
            plain.as_concrete_TypeRef(),
            &mut error,
        )
    };
    if sealed.is_null() {
        return Err(said("seal the key", error));
    }
    // SAFETY: the data just made, owned here.
    let sealed = unsafe { CFData::wrap_under_create_rule(sealed) };
    Ok(Handle::from([
        ("key".to_owned(), B64.encode(blob)),
        ("sealed".to_owned(), B64.encode(sealed.bytes())),
    ]))
}

fn unseal(handle: &Handle) -> Result<Vec<u8>, String> {
    unseal_saying(handle, None)
}

/// [`unseal`], for a key that asks: `context` is what its dialog says.
fn unseal_saying(
    handle: &Handle,
    context: Option<&core_foundation::base::CFType>,
) -> Result<Vec<u8>, String> {
    let key = open_saying(&part(handle, "key")?, context)?;
    let sealed = CFData::from_buffer(&part(handle, "sealed")?);
    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: a live key, a constant, live data and an out-pointer. For
    // a key that asks, this is where the system's dialog appears, and
    // the call returns when the person has answered it.
    let plain = unsafe {
        SecKeyCreateDecryptedData(
            key.0,
            kSecKeyAlgorithmECIESEncryptionCofactorVariableIVX963SHA256AESGCM,
            sealed.as_concrete_TypeRef(),
            &mut error,
        )
    };
    if plain.is_null() {
        return Err(said("open the sealed key", error));
    }
    // SAFETY: the data just made, owned here.
    Ok(unsafe { CFData::wrap_under_create_rule(plain) }
        .bytes()
        .to_vec())
}

pub(super) struct Enclave;

impl Holder for Enclave {
    fn store(&self) -> Store {
        Store::SecureEnclave
    }

    fn create(&self, _label: &str) -> Result<Made, String> {
        let (key, blob) = make()?;
        let point = point(&key)?;
        // Kept only if the blob finds the same key again.
        let again = open(&blob)?;
        if self::point(&again)? != point {
            return Err("the Secure Enclave gave back another key than it made".to_owned());
        }
        let handle = Handle::from([("key".to_owned(), B64.encode(&blob))]);
        Ok((handle, point, Arc::new(again)))
    }

    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String> {
        let key = open(&part(handle, "key")?)?;
        Ok((point(&key)?, Arc::new(key)))
    }
}

impl Sealer for Enclave {
    fn store(&self) -> Store {
        Store::SecureEnclaveSealed
    }

    fn seal(&self, secret: &[u8], _label: &str) -> Result<Handle, String> {
        seal(secret)
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        unseal(handle)
    }
}

#[cfg(target_os = "macos")]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    /// `SecuritySession.h`: what the session a program runs in may do.
    fn SessionGetInfo(session: u32, session_id: *mut u32, attributes: *mut u32) -> i32;
}

/// Whether this program runs in a session that can put a dialog on the
/// Mac's screen (`sessionHasGraphicAccess`): one started at the Mac, and
/// not over SSH or by the system.
#[cfg(target_os = "macos")]
fn at_the_screen() -> bool {
    const CALLER: u32 = u32::MAX;
    const HAS_GRAPHIC_ACCESS: u32 = 0x10;
    let mut attributes = 0u32;
    // SAFETY: the caller's own session, and an out-value the call fills.
    let status = unsafe { SessionGetInfo(CALLER, ptr::null_mut(), &mut attributes) };
    status == 0 && attributes & HAS_GRAPHIC_ACCESS != 0
}

#[cfg(target_os = "macos")]
const NOT_AT_THE_SCREEN: &str = "the Mac asks for Touch ID or your password at its own screen, \
                                 and this program wasn't started there";

#[cfg(target_os = "macos")]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    /// `SecTask.h`: this program, as the system's code signing sees it.
    fn SecTaskCreateFromSelf(
        allocator: core_foundation::base::CFAllocatorRef,
    ) -> core_foundation::base::CFTypeRef;
    /// `SecTask.h`: what this program's signature says of one entitlement;
    /// null when it has none by that name.
    fn SecTaskCopyValueForEntitlement(
        task: core_foundation::base::CFTypeRef,
        entitlement: CFStringRef,
        error: *mut CFErrorRef,
    ) -> core_foundation::base::CFTypeRef;
}

/// Whether this program's signature gives it a place of its own in the
/// data protection keychain: an application identifier or a keychain
/// access group, which macOS lets a program claim only when a
/// provisioning profile of its developer's grants it. A program built
/// from source, signed ad hoc or signed without a profile has neither.
/// Asked of the signature, so nothing is added to any keychain to find
/// out.
#[cfg(target_os = "macos")]
fn has_own_keychain_group() -> bool {
    // SAFETY: `SecTaskCreateFromSelf` takes the default allocator and
    // hands over one reference, or null; each value copied from it is
    // likewise owned here and released once. Null errors are allowed.
    unsafe {
        let task = SecTaskCreateFromSelf(kCFAllocatorDefault);
        if task.is_null() {
            return false;
        }
        let task = CFType::wrap_under_create_rule(task);
        ["keychain-access-groups", "com.apple.application-identifier"]
            .iter()
            .any(|name| {
                let value = SecTaskCopyValueForEntitlement(
                    task.as_CFTypeRef(),
                    CFString::new(name).as_concrete_TypeRef(),
                    ptr::null_mut(),
                );
                if value.is_null() {
                    return false;
                }
                drop(CFType::wrap_under_create_rule(value));
                true
            })
    }
}

/// The data protection keychain, keeping an item that is read only with
/// the person and only by the signed copy of Pace Remote that added it
/// (its keychain access group). The Mac puts its question on its own
/// screen, so this is used only by a program started there.
#[cfg(target_os = "macos")]
pub(super) struct KeychainPresence;

/// Why this copy of Pace Remote cannot keep a key for itself alone.
#[cfg(target_os = "macos")]
const UNSIGNED: &str = "this copy of Pace Remote isn't signed with an identity the Mac's Keychain \
                        keeps a key for (it was built from source, or signed without its \
                        developer's application identifier), so the Mac couldn't tell it from \
                        another program asking for the key";

#[cfg(target_os = "macos")]
impl Sealer for KeychainPresence {
    fn store(&self) -> Store {
        Store::KeychainPresence
    }

    fn seal(&self, secret: &[u8], label: &str) -> Result<Handle, String> {
        use security_framework_sys::access_control::{
            kSecAccessControlUserPresence, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        };
        self.ready()?;
        let mut error: CFErrorRef = ptr::null_mut();
        // SAFETY: a constant the framework owns, flags, and an out-pointer
        // for the error.
        let access = unsafe {
            SecAccessControlCreateWithFlags(
                kCFAllocatorDefault,
                kSecAttrAccessibleWhenUnlockedThisDeviceOnly.cast(),
                kSecAccessControlUserPresence,
                &mut error,
            )
        };
        if access.is_null() {
            return Err(said("set who may read a key", error));
        }
        // SAFETY: the object just made, owned from here.
        let access = unsafe { CFType::wrap_under_create_rule(access.cast()) };
        let id = super::random_name();
        // SAFETY (each `unsafe` below): reads of constants the Security
        // framework owns for the life of the program.
        let mut pairs = item(&id, Place::Protected);
        pairs.push((
            string(unsafe { kSecAttrLabel }),
            CFString::new(label).as_CFType(),
        ));
        pairs.push((
            string(unsafe { kSecValueData }),
            CFData::from_buffer(secret).as_CFType(),
        ));
        // When it may be read, and that it never leaves this Mac, are in
        // the access control: the item takes no `kSecAttrAccessible`
        // beside one.
        pairs.push((string(unsafe { kSecAttrAccessControl }), access));
        pairs.push((
            string(unsafe { kSecAttrSynchronizable }),
            CFBoolean::false_value().as_CFType(),
        ));
        let attributes = CFDictionary::from_CFType_pairs(&pairs);
        // SAFETY: a live dictionary; no result is asked for. Adding asks
        // nobody: it is reading the item that takes the person.
        match unsafe { SecItemAdd(attributes.as_concrete_TypeRef(), ptr::null_mut()) } {
            0 => Ok(Handle::from([
                ("id".to_owned(), id),
                (PLACE.to_owned(), PROTECTED.to_owned()),
            ])),
            // Never the file keychain instead: its items are not kept
            // for one program's signature.
            MISSING_ENTITLEMENT => Err(UNSIGNED.to_owned()),
            other => Err(status("keep the key", other)),
        }
    }

    fn unseal(&self, handle: &Handle, to: &str) -> Result<Vec<u8>, String> {
        if !at_the_screen() {
            return Err(NOT_AT_THE_SCREEN.to_owned());
        }
        let id = handle
            .get("id")
            .ok_or_else(|| "the note doesn't say which Keychain item".to_owned())?;
        let mut pairs = item(id, Place::Protected);
        pairs.push((
            // SAFETY: a constant the framework owns.
            string(unsafe { kSecReturnData }),
            CFBoolean::true_value().as_CFType(),
        ));
        // macOS shows this as "<program> is trying to <reason>". Only a
        // program the Keychain keeps this item for gets as far as the
        // dialog, so the reason is this program's own.
        if let Some(context) = dialog::context(to) {
            // SAFETY: a constant the framework owns.
            let key = string(unsafe { dialog::kSecUseAuthenticationContext });
            pairs.push((key, context));
        }
        let query = CFDictionary::from_CFType_pairs(&pairs);
        let mut found: core_foundation::base::CFTypeRef = ptr::null();
        // SAFETY: a live dictionary and an out-pointer the call fills
        // with data this function then owns. This is where the Mac's
        // dialog appears; the call returns when the person has answered.
        let read = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut found) };
        if read != 0 || found.is_null() {
            return Err(match read {
                // errSecUserCanceled, errSecAuthFailed.
                -128 | -25293 => "Touch ID or your password wasn't given".to_owned(),
                // errSecItemNotFound: gone, or another program's.
                -25300 => "the Keychain has no such key for this copy of Pace Remote: it was \
                           kept by a copy signed differently, or it was deleted"
                    .to_owned(),
                MISSING_ENTITLEMENT => UNSIGNED.to_owned(),
                other => status("give the key", other),
            });
        }
        // SAFETY: `kSecReturnData` makes the result a CFData, owned here.
        let data = unsafe { CFData::wrap_under_create_rule(found.cast()) };
        Ok(data.bytes().to_vec())
    }

    fn forget(&self, handle: &Handle) {
        Keychain.forget(handle);
    }

    fn ready(&self) -> Result<(), String> {
        if !at_the_screen() {
            return Err("this program wasn't started at the Mac's screen".to_owned());
        }
        if !has_own_keychain_group() {
            return Err(UNSIGNED.to_owned());
        }
        Ok(())
    }
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    /// `SecItem.h`: when an item in the data protection keychain can be
    /// read, and whether it may leave this device.
    static kSecAttrAccessible: CFStringRef;
    /// `SecItem.h`: on a Mac, use the data protection keychain and not the
    /// file keychain. (macOS 10.15 and later; every iPhone uses it.)
    static kSecUseDataProtectionKeychain: CFStringRef;
}

/// `errSecMissingEntitlement`: this program is not signed with what the
/// data protection keychain asks for.
const MISSING_ENTITLEMENT: i32 = -34018;

/// What a handle says of an item in the data protection keychain. A handle
/// without it, on a Mac, is an item in the file keychain.
const PLACE: &str = "place";
const PROTECTED: &str = "protected";

/// Which of the system's keychains holds an item.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The data protection keychain: this device only, never synchronized.
    Protected,
    /// A Mac's file keychain.
    File,
}

impl Place {
    fn of(handle: &Handle) -> Self {
        if cfg!(target_os = "ios") || handle.get(PLACE).is_some_and(|p| p == PROTECTED) {
            Self::Protected
        } else {
            Self::File
        }
    }
}

/// The account's Keychain: a generic password item per key.
pub(super) struct Keychain;

/// Every Keychain item of Pace Remote's, in the file keychain and the data
/// protection one, by its account (the note's id), with its label. Asks
/// nobody: only attributes are read.
#[cfg(target_os = "macos")]
pub(super) fn list() -> Result<Vec<(Handle, String)>, String> {
    use core_foundation::array::CFArray;
    use security_framework_sys::item::{kSecMatchLimit, kSecMatchLimitAll, kSecReturnAttributes};
    let mut out = Vec::new();
    for place in [Place::File, Place::Protected] {
        // SAFETY (each `unsafe` below): reads of constants the Security
        // framework owns for the life of the program.
        let mut pairs = vec![
            (
                string(unsafe { kSecClass }),
                string(unsafe { kSecClassGenericPassword }).as_CFType(),
            ),
            (
                string(unsafe { kSecAttrService }),
                CFString::new(SERVICE).as_CFType(),
            ),
            (
                string(unsafe { kSecMatchLimit }),
                string(unsafe { kSecMatchLimitAll }).as_CFType(),
            ),
            (
                string(unsafe { kSecReturnAttributes }),
                CFBoolean::true_value().as_CFType(),
            ),
        ];
        if place == Place::Protected {
            pairs.push((
                string(unsafe { kSecUseDataProtectionKeychain }),
                CFBoolean::true_value().as_CFType(),
            ));
        }
        let query = CFDictionary::from_CFType_pairs(&pairs);
        let mut found = ptr::null();
        // SAFETY: a live dictionary and an out-pointer the call fills with
        // an array this function then owns.
        let code = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut found) };
        match code {
            0 if !found.is_null() => {}
            // errSecItemNotFound: none there.
            -25300 => continue,
            MISSING_ENTITLEMENT => continue,
            other => return Err(status("be listed", other)),
        }
        // SAFETY: with kSecMatchLimitAll and kSecReturnAttributes the
        // result is a CFArray of CFDictionary, owned here.
        let items: CFArray<CFDictionary> = unsafe { CFArray::wrap_under_create_rule(found.cast()) };
        for item in items.iter() {
            let text = |key: CFStringRef| -> Option<String> {
                // SAFETY: a constant the framework owns.
                let key = string(key);
                item.find(key.as_concrete_TypeRef().cast())
                    .map(|v| unsafe { CFType::wrap_under_get_rule(*v) })
                    .and_then(|v| v.downcast::<CFString>())
                    .map(|s| s.to_string())
            };
            // SAFETY: constants the framework owns.
            let Some(id) = text(unsafe { kSecAttrAccount }) else {
                continue;
            };
            let label = text(unsafe { kSecAttrLabel }).unwrap_or_default();
            let mut handle = Handle::from([("id".to_owned(), id)]);
            if place == Place::Protected {
                handle.insert(PLACE.to_owned(), PROTECTED.to_owned());
            }
            out.push((handle, label));
        }
    }
    Ok(out)
}

fn item(id: &str, place: Place) -> Vec<(CFString, CFType)> {
    // SAFETY (each `unsafe` below): reads of constants the Security
    // framework owns for the life of the program.
    let mut pairs = vec![
        (
            string(unsafe { kSecClass }),
            string(unsafe { kSecClassGenericPassword }).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrService }),
            CFString::new(SERVICE).as_CFType(),
        ),
        (
            string(unsafe { kSecAttrAccount }),
            CFString::new(id).as_CFType(),
        ),
    ];
    if place == Place::Protected {
        pairs.push((
            string(unsafe { kSecUseDataProtectionKeychain }),
            CFBoolean::true_value().as_CFType(),
        ));
    }
    pairs
}

/// Adds an item, and returns the system's status. In the data protection
/// keychain it opens once the device has been unlocked since it started,
/// as an enclave key does, and never leaves this device.
fn add(id: &str, place: Place, secret: &[u8], label: &str) -> i32 {
    // SAFETY (each `unsafe` below): reads of constants the Security
    // framework owns for the life of the program.
    let mut pairs = item(id, place);
    pairs.push((
        string(unsafe { kSecAttrLabel }),
        CFString::new(label).as_CFType(),
    ));
    pairs.push((
        string(unsafe { kSecValueData }),
        CFData::from_buffer(secret).as_CFType(),
    ));
    if place == Place::Protected {
        pairs.push((
            string(unsafe { kSecAttrAccessible }),
            string(unsafe { kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly }).as_CFType(),
        ));
        pairs.push((
            string(unsafe { kSecAttrSynchronizable }),
            CFBoolean::false_value().as_CFType(),
        ));
    }
    let attributes = CFDictionary::from_CFType_pairs(&pairs);
    // SAFETY: a live dictionary; no result is asked for.
    unsafe { SecItemAdd(attributes.as_concrete_TypeRef(), ptr::null_mut()) }
}

fn status(what: &str, status: i32) -> String {
    match status {
        // errSecInteractionNotAllowed: the Keychain wants to ask, and
        // this program runs where it cannot (over SSH, as a service).
        -25308 => {
            format!("the Keychain wouldn't {what}: it wants to ask you, and can't from here")
        }
        _ => format!("the Keychain wouldn't {what} (error {status})"),
    }
}

impl Sealer for Keychain {
    fn store(&self) -> Store {
        Store::Keychain
    }

    fn seal(&self, secret: &[u8], label: &str) -> Result<Handle, String> {
        let id = super::random_name();
        // SAFETY: geteuid has no arguments and cannot fail.
        let root = cfg!(target_os = "macos") && unsafe { libc::geteuid() } == 0;
        let mut added = if root {
            MISSING_ENTITLEMENT
        } else {
            add(&id, Place::Protected, secret, label)
        };
        let mut handle = Handle::from([("id".to_owned(), id.clone())]);
        if added == 0 {
            handle.insert(PLACE.to_owned(), PROTECTED.to_owned());
        } else if added == MISSING_ENTITLEMENT && cfg!(target_os = "macos") {
            added = add(&id, Place::File, secret, label);
        }
        if added != 0 {
            return Err(status("keep the key", added));
        }
        Ok(handle)
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        let id = handle
            .get("id")
            .ok_or_else(|| "the note doesn't say which Keychain item".to_owned())?;
        let mut pairs = item(id, Place::of(handle));
        pairs.push((
            // SAFETY: a constant the framework owns.
            string(unsafe { kSecReturnData }),
            CFBoolean::true_value().as_CFType(),
        ));
        let query = CFDictionary::from_CFType_pairs(&pairs);
        let mut found: core_foundation::base::CFTypeRef = ptr::null();
        // SAFETY: a live dictionary and an out-pointer the call fills
        // with data this function then owns.
        let read = unsafe { SecItemCopyMatching(query.as_concrete_TypeRef(), &mut found) };
        if read != 0 || found.is_null() {
            return Err(status("give the key", read));
        }
        // SAFETY: `kSecReturnData` makes the result a CFData, owned here.
        let data = unsafe { CFData::wrap_under_create_rule(found.cast()) };
        Ok(data.bytes().to_vec())
    }

    fn forget(&self, handle: &Handle) {
        if let Some(id) = handle.get("id") {
            let query = CFDictionary::from_CFType_pairs(&item(id, Place::of(handle)));
            // SAFETY: a live dictionary.
            unsafe { SecItemDelete(query.as_concrete_TypeRef()) };
        }
    }
}
