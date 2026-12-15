//! The computer's TPM 2.0 on Linux, spoken to directly.
//!
//! The kernel gives every TPM 2.0 a device, `/dev/tpmrm0`, that takes TPM
//! commands as bytes and keeps each program's keys apart. The handful of
//! commands used here are written out by hand (TCG TPM 2.0 Library, Part
//! 3), so nothing is linked and no daemon is needed.
//!
//! Every key hangs under one parent: a storage key the TPM derives from
//! its owner seed and the template below, the same key every time, so it
//! is made when needed and never stored. A key made under it comes back as
//! a blob only this TPM can load; the note in the device's folder holds
//! the blob (`keystore::Handle`). Clearing the TPM changes the seed, and
//! every blob is then useless: that is what binds a key to the computer.
//!
//! - **Held** ([`Holder`]): a P-256 signing key the TPM makes
//!   (`fixedTPM`, `sensitiveDataOrigin`), signs with, and never gives out.
//! - **Sealed** ([`Sealer`]): a 32-byte key the TPM keeps as a sealed
//!   object and gives back to whoever holds the blob on this computer; the
//!   secret itself is encrypted with it (AES-256-GCM), since a sealed
//!   object holds at most 128 bytes.
//!
//! No key has a password or a policy: what stops another account is the
//! blob's file mode, and what stops another computer is the TPM. A TPM
//! whose owner password is set is left alone.
//!
//! The device is used only by an account that may open it, which on most
//! distributions means root or the `tss` group.

use super::{Handle, Holder, Made, Sealer, Signer, Store};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::FileTypeExt, net::UnixStream},
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Names another TPM than `/dev/tpmrm0`: a second chip's device, or the
/// socket of a software TPM (`swtpm socket`) for trying this without a
/// chip or without root (docs/development.md). Under the stand-in guard
/// no TPM is used unless this names one.
pub const DEVICE_VARIABLE: &str = "PACE_TPM_DEVICE";

const DEVICE: &str = "/dev/tpmrm0";

const ST_NO_SESSIONS: u16 = 0x8001;
const ST_SESSIONS: u16 = 0x8002;
const ST_HASHCHECK: u16 = 0x8024;
const RH_OWNER: u32 = 0x4000_0001;
const RH_NULL: u32 = 0x4000_0007;
const RS_PW: u32 = 0x4000_0009;
const CC_CREATE_PRIMARY: u32 = 0x131;
const CC_CREATE: u32 = 0x153;
const CC_LOAD: u32 = 0x157;
const CC_SIGN: u32 = 0x15d;
const CC_UNSEAL: u32 = 0x15e;
const CC_FLUSH_CONTEXT: u32 = 0x165;
const CC_GET_CAPABILITY: u32 = 0x17a;
const ALG_AES: u16 = 0x0006;
const ALG_KEYEDHASH: u16 = 0x0008;
const ALG_SHA256: u16 = 0x000b;
const ALG_NULL: u16 = 0x0010;
const ALG_ECDSA: u16 = 0x0018;
const ALG_ECC: u16 = 0x0023;
const ALG_CFB: u16 = 0x0043;
const ECC_NIST_P256: u16 = 0x0003;

// Object attributes (TPMA_OBJECT).
const FIXED_TPM: u32 = 1 << 1;
const FIXED_PARENT: u32 = 1 << 4;
const SENSITIVE_DATA_ORIGIN: u32 = 1 << 5;
const USER_WITH_AUTH: u32 = 1 << 6;
const NO_DA: u32 = 1 << 10;
const RESTRICTED: u32 = 1 << 16;
const DECRYPT: u32 = 1 << 17;
const SIGN: u32 = 1 << 18;

/// The TPM is out of room for loaded keys (`TPM_RC_OBJECT_MEMORY`).
const RC_OBJECT_MEMORY: u32 = 0x902;

#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u16(mut self, v: u16) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn raw(mut self, v: &[u8]) -> Self {
        self.0.extend_from_slice(v);
        self
    }
    /// A sized buffer (TPM2B): the length, then the bytes.
    fn sized(self, v: &[u8]) -> Self {
        self.u16(v.len() as u16).raw(v)
    }
}

/// Reads a response's fields in order.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("the TPM's answer is cut short".to_owned());
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn sized(&mut self) -> Result<&'a [u8], String> {
        let n = self.u16()? as usize;
        self.take(n)
    }
    /// A sized buffer with its length, as it must be handed back.
    fn sized_whole(&mut self) -> Result<&'a [u8], String> {
        let start = self.0;
        let n = self.u16()? as usize;
        self.take(n)?;
        Ok(&start[..n + 2])
    }
}

/// The storage key everything hangs under: P-256, restricted to
/// decrypting its children, with AES-128-CFB for wrapping them.
fn parent_template() -> Vec<u8> {
    Bytes::default()
        .u16(ALG_ECC)
        .u16(ALG_SHA256)
        .u32(
            FIXED_TPM
                | FIXED_PARENT
                | SENSITIVE_DATA_ORIGIN
                | USER_WITH_AUTH
                | NO_DA
                | RESTRICTED
                | DECRYPT,
        )
        .u16(0) // no policy
        .u16(ALG_AES)
        .u16(128)
        .u16(ALG_CFB)
        .u16(ALG_NULL) // scheme
        .u16(ECC_NIST_P256)
        .u16(ALG_NULL) // key derivation
        .u16(0) // x
        .u16(0) // y
        .0
}

/// A P-256 key that signs with ECDSA over SHA-256, made by the TPM and
/// bound to it.
fn signing_template() -> Vec<u8> {
    Bytes::default()
        .u16(ALG_ECC)
        .u16(ALG_SHA256)
        .u32(FIXED_TPM | FIXED_PARENT | SENSITIVE_DATA_ORIGIN | USER_WITH_AUTH | NO_DA | SIGN)
        .u16(0)
        .u16(ALG_NULL) // no symmetric key: it wraps nothing
        .u16(ALG_ECDSA)
        .u16(ALG_SHA256)
        .u16(ECC_NIST_P256)
        .u16(ALG_NULL)
        .u16(0)
        .u16(0)
        .0
}

/// A sealed object: bytes the TPM gives back to whoever loads the blob.
fn sealed_template() -> Vec<u8> {
    Bytes::default()
        .u16(ALG_KEYEDHASH)
        .u16(ALG_SHA256)
        .u32(FIXED_TPM | FIXED_PARENT | USER_WITH_AUTH | NO_DA)
        .u16(0)
        .u16(ALG_NULL)
        .u16(0)
        .0
}

enum Channel {
    Device(fs::File),
    Socket(UnixStream),
}

/// An open TPM.
struct Link {
    channel: Channel,
}

/// The TPM this run uses: the one named, or the computer's own.
fn device_path() -> Result<PathBuf, String> {
    match std::env::var_os(DEVICE_VARIABLE) {
        Some(path) if !path.is_empty() => Ok(PathBuf::from(path)),
        _ if crate::standin::only() => Err(format!(
            "{} is set and {DEVICE_VARIABLE} names no TPM, so this computer's own is left alone",
            crate::standin::VARIABLE
        )),
        _ => Ok(PathBuf::from(DEVICE)),
    }
}

impl Link {
    fn open(device: &Option<PathBuf>) -> Result<Self, String> {
        let path = match device {
            Some(path) => path.clone(),
            None => device_path()?,
        };
        let meta = fs::metadata(&path).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!(
                    "this computer has no TPM 2.0 ({} isn't there)",
                    path.display()
                )
            }
            _ => format!("the TPM at {} can't be read: {e}", path.display()),
        })?;
        let channel = if meta.file_type().is_socket() {
            Channel::Socket(
                UnixStream::connect(&path)
                    .map_err(|e| format!("the TPM at {} doesn't answer: {e}", path.display()))?,
            )
        } else {
            Channel::Device(
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)
                    .map_err(|e| match e.kind() {
                        std::io::ErrorKind::PermissionDenied => format!(
                            "this account may not use the computer's TPM ({}: only root and \
                             its group, usually tss, may)",
                            path.display()
                        ),
                        _ => format!("the TPM at {} can't be opened: {e}", path.display()),
                    })?,
            )
        };
        Ok(Self { channel })
    }

    /// Whether loaded keys must be flushed by hand: a software TPM's
    /// socket has no kernel in front of it keeping programs' keys apart.
    fn bare(&self) -> bool {
        matches!(self.channel, Channel::Socket(_))
    }

    fn exchange(&mut self, command: &[u8]) -> Result<Vec<u8>, String> {
        let io = |e: std::io::Error| format!("the TPM stopped answering: {e}");
        match &mut self.channel {
            Channel::Device(file) => {
                file.write_all(command).map_err(io)?;
                let mut answer = vec![0u8; 4096];
                let n = file.read(&mut answer).map_err(io)?;
                answer.truncate(n);
                Ok(answer)
            }
            Channel::Socket(stream) => {
                stream.write_all(command).map_err(io)?;
                let mut answer = vec![0u8; 10];
                stream.read_exact(&mut answer).map_err(io)?;
                let size = u32::from_be_bytes(answer[2..6].try_into().unwrap()) as usize;
                if !(10..=4096).contains(&size) {
                    return Err("the TPM's answer has an impossible length".to_owned());
                }
                answer.resize(size, 0);
                stream.read_exact(&mut answer[10..]).map_err(io)?;
                Ok(answer)
            }
        }
    }

    /// Runs one command. `handles` are the handles it names; with `auth`
    /// the first of them is authorized with an empty password. Returns
    /// what follows the answer's header: handles, then for a command with
    /// `auth` the size of the parameters, then the parameters.
    fn run(
        &mut self,
        code: u32,
        handles: &[u32],
        auth: bool,
        params: &[u8],
    ) -> Result<Vec<u8>, u32> {
        let mut body = Bytes::default();
        for handle in handles {
            body = body.u32(*handle);
        }
        if auth {
            // One password session: the handle, no nonce, no attributes,
            // an empty password.
            body = body.u32(9).u32(RS_PW).u16(0).raw(&[0]).u16(0);
        }
        let body = body.raw(params).0;
        let command = Bytes::default()
            .u16(if auth { ST_SESSIONS } else { ST_NO_SESSIONS })
            .u32(10 + body.len() as u32)
            .u32(code)
            .raw(&body)
            .0;
        let answer = self.exchange(&command).map_err(|_| u32::MAX)?;
        if answer.len() < 10 {
            return Err(u32::MAX);
        }
        match u32::from_be_bytes(answer[6..10].try_into().unwrap()) {
            0 => Ok(answer[10..].to_vec()),
            rc => Err(rc),
        }
    }

    /// The parent key, loaded: made again from the owner seed.
    fn parent(&mut self) -> Result<u32, String> {
        let params = Bytes::default()
            .sized(&[0, 0, 0, 0]) // no password, no data
            .sized(&parent_template())
            .u16(0) // no outside information
            .u32(0) // no PCRs
            .0;
        let mut made = self.run(CC_CREATE_PRIMARY, &[RH_OWNER], true, &params);
        if made == Err(RC_OBJECT_MEMORY) && self.bare() {
            // Keys left loaded by a run that was killed.
            self.flush_all();
            made = self.run(CC_CREATE_PRIMARY, &[RH_OWNER], true, &params);
        }
        let answer = made.map_err(|rc| match rc {
            // TPM_RC_BAD_AUTH and TPM_RC_AUTH_FAIL, for the first session.
            0x9a2 | 0x98e => "the TPM's owner password is set, so only its administrator can \
                              make keys in it"
                .to_owned(),
            rc => says("make its storage key", rc),
        })?;
        Reader(&answer).u32()
    }

    /// Makes an object under `parent` from `template`, with `data` sealed
    /// in it (none for a key the TPM makes). The private and public blobs.
    fn create(
        &mut self,
        parent: u32,
        template: &[u8],
        data: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let sensitive = Bytes::default().u16(0).sized(data).0;
        let params = Bytes::default()
            .sized(&sensitive)
            .sized(template)
            .u16(0)
            .u32(0)
            .0;
        let answer = self
            .run(CC_CREATE, &[parent], true, &params)
            .map_err(|rc| says("make a key", rc))?;
        let mut r = Reader(&answer);
        r.u32()?;
        Ok((r.sized_whole()?.to_vec(), r.sized_whole()?.to_vec()))
    }

    fn load(&mut self, parent: u32, private: &[u8], public: &[u8]) -> Result<u32, String> {
        let params = Bytes::default().raw(private).raw(public).0;
        let answer = self.run(CC_LOAD, &[parent], true, &params).map_err(|rc| {
            match rc & 0xbf {
                // TPM_RC_INTEGRITY: the blob was made by another TPM, or
                // by this one before it was cleared.
                0x9f => "this computer's TPM didn't make it (the folder comes from another \
                         computer, or the TPM was cleared since)"
                    .to_owned(),
                _ => says("load the key", rc),
            }
        })?;
        Reader(&answer).u32()
    }

    fn sign(&mut self, key: u32, digest: &[u8; 32]) -> Result<[u8; 64], String> {
        let params = Bytes::default()
            .sized(digest)
            .u16(ALG_NULL) // the key's own scheme
            .u16(ST_HASHCHECK)
            .u32(RH_NULL)
            .u16(0)
            .0;
        let answer = self
            .run(CC_SIGN, &[key], true, &params)
            .map_err(|rc| says("sign", rc))?;
        let mut r = Reader(&answer);
        r.u32()?;
        if r.u16()? != ALG_ECDSA || r.u16()? != ALG_SHA256 {
            return Err("the TPM signed with another scheme than ECDSA over SHA-256".to_owned());
        }
        let mut out = [0u8; 64];
        for half in [0, 32] {
            let part = r.sized()?;
            if part.len() > 32 {
                return Err("the TPM's signature isn't a P-256 signature".to_owned());
            }
            out[half + 32 - part.len()..half + 32].copy_from_slice(part);
        }
        Ok(out)
    }

    fn unseal(&mut self, item: u32) -> Result<Vec<u8>, String> {
        let answer = self
            .run(CC_UNSEAL, &[item], true, &[])
            .map_err(|rc| says("unseal the key", rc))?;
        let mut r = Reader(&answer);
        r.u32()?;
        Ok(r.sized()?.to_vec())
    }

    fn flush(&mut self, handle: u32) {
        let _ = self.run(CC_FLUSH_CONTEXT, &[], false, &handle.to_be_bytes());
    }

    /// Unloads every loaded key: only ever on a software TPM's socket,
    /// which this program has to itself.
    fn flush_all(&mut self) {
        // TPM_CAP_HANDLES, from the first transient handle.
        let params = Bytes::default().u32(1).u32(0x8000_0000).u32(16).0;
        let Ok(answer) = self.run(CC_GET_CAPABILITY, &[], false, &params) else {
            return;
        };
        let mut r = Reader(&answer);
        let (Ok(_), Ok(_), Ok(count)) = (r.take(1), r.u32(), r.u32()) else {
            return;
        };
        for _ in 0..count.min(16) {
            if let Ok(handle) = r.u32() {
                self.flush(handle);
            }
        }
    }
}

fn says(what: &str, rc: u32) -> String {
    if rc == u32::MAX {
        format!("the TPM didn't answer when asked to {what}")
    } else {
        format!("the TPM wouldn't {what} (error {rc:#x})")
    }
}

/// The public point in a key's public blob.
fn point_of(public: &[u8]) -> Result<[u8; 65], String> {
    let not_ours = || "the blob isn't a P-256 signing key of this program's".to_owned();
    let mut r = Reader(public);
    r.u16()?;
    if r.u16()? != ALG_ECC {
        return Err(not_ours());
    }
    r.u16()?;
    r.u32()?;
    r.sized()?;
    if r.u16()? != ALG_NULL || r.u16()? != ALG_ECDSA || r.u16()? != ALG_SHA256 {
        return Err(not_ours());
    }
    if r.u16()? != ECC_NIST_P256 || r.u16()? != ALG_NULL {
        return Err(not_ours());
    }
    let mut point = [0u8; 65];
    point[0] = 4;
    for half in [1, 33] {
        let part = r.sized()?;
        if part.len() > 32 {
            return Err(not_ours());
        }
        point[half + 32 - part.len()..half + 32].copy_from_slice(part);
    }
    Ok(point)
}

fn blobs(handle: &Handle) -> Result<(Vec<u8>, Vec<u8>), String> {
    let part = |name: &str| {
        handle
            .get(name)
            .and_then(|text| B64.decode(text).ok())
            .ok_or_else(|| format!("the note has no {name} blob"))
    };
    Ok((part("private")?, part("public")?))
}

fn handle_of(private: &[u8], public: &[u8]) -> Handle {
    Handle::from([
        ("private".to_owned(), B64.encode(private)),
        ("public".to_owned(), B64.encode(public)),
    ])
}

/// A key the TPM holds, loaded when first used and kept loaded: one
/// command per signature after that.
struct Held {
    device: Option<PathBuf>,
    private: Vec<u8>,
    public: Vec<u8>,
    loaded: Mutex<Option<(Link, u32)>>,
}

impl Held {
    fn load(&self) -> Result<(Link, u32), String> {
        let mut link = Link::open(&self.device)?;
        let parent = link.parent()?;
        let key = link.load(parent, &self.private, &self.public);
        link.flush(parent);
        Ok((link, key?))
    }
}

impl Signer for Held {
    fn sign(&self, message: &[u8]) -> Result<[u8; 64], String> {
        let digest: [u8; 32] = Sha256::digest(message).into();
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        // A key that was loaded may be gone (the computer slept, the
        // TPM was reset): it is loaded again, once.
        for fresh in [false, true] {
            if fresh || loaded.is_none() {
                *loaded = Some(self.load()?);
            }
            let (link, key) = loaded.as_mut().expect("just loaded");
            let signed = link.sign(*key, &digest);
            if link.bare() {
                // Nothing keeps a software TPM's keys apart: unload.
                link.flush(*key);
                *loaded = None;
                return signed;
            }
            match signed {
                Ok(signature) => return Ok(signature),
                Err(e) if fresh => return Err(e),
                Err(_) => {}
            }
        }
        unreachable!("the second try returns")
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Ok(mut loaded) = self.loaded.lock()
            && let Some((link, key)) = loaded.as_mut()
        {
            link.flush(*key);
        }
    }
}

/// The TPM as a store: the computer's own, or the one
/// [`DEVICE_VARIABLE`] names.
#[derive(Default)]
pub(super) struct Tpm {
    /// Another TPM than those, for this module's own test.
    device: Option<PathBuf>,
}

impl Holder for Tpm {
    fn store(&self) -> Store {
        Store::Tpm
    }

    fn create(&self, _label: &str) -> Result<Made, String> {
        let mut link = Link::open(&self.device)?;
        let parent = link.parent()?;
        let made = link.create(parent, &signing_template(), &[]);
        link.flush(parent);
        // A software TPM's socket takes one caller at a time.
        drop(link);
        let (private, public) = made?;
        let handle = handle_of(&private, &public);
        let (point, signer) = self.open(&handle)?;
        Ok((handle, point, signer))
    }

    fn open(&self, handle: &Handle) -> Result<([u8; 65], Arc<dyn Signer>), String> {
        let (private, public) = blobs(handle)?;
        let point = point_of(&public)?;
        let held = Held {
            device: self.device.clone(),
            private,
            public,
            loaded: Mutex::new(None),
        };
        // Loading proves the blob is this TPM's, and that its two halves
        // belong together: the public point is the key's own.
        let (mut link, key) = held.load()?;
        if link.bare() {
            link.flush(key);
        } else {
            *held.loaded.lock().unwrap() = Some((link, key));
        }
        Ok((point, Arc::new(held)))
    }
}

impl Sealer for Tpm {
    fn store(&self) -> Store {
        Store::TpmSealed
    }

    fn seal(&self, secret: &[u8], _label: &str) -> Result<Handle, String> {
        let rng = SystemRandom::new();
        let (mut wrapping, mut nonce) = ([0u8; 32], [0u8; 12]);
        rng.fill(&mut wrapping)
            .and_then(|()| rng.fill(&mut nonce))
            .map_err(|_| "the system gave no random bytes".to_owned())?;
        let mut link = Link::open(&self.device)?;
        let parent = link.parent()?;
        let made = link.create(parent, &sealed_template(), &wrapping);
        link.flush(parent);
        let (private, public) = made?;
        let key = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &wrapping).expect("a 32-byte key"),
        );
        let mut sealed = secret.to_vec();
        key.seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut sealed,
        )
        .map_err(|_| "encrypting the key failed".to_owned())?;
        let mut handle = handle_of(&private, &public);
        handle.insert("nonce".to_owned(), B64.encode(nonce));
        handle.insert("sealed".to_owned(), B64.encode(sealed));
        Ok(handle)
    }

    fn unseal(&self, handle: &Handle, _to: &str) -> Result<Vec<u8>, String> {
        let (private, public) = blobs(handle)?;
        let part = |name: &str| {
            handle
                .get(name)
                .and_then(|text| B64.decode(text).ok())
                .ok_or_else(|| format!("the note has no {name}"))
        };
        let nonce: [u8; 12] = part("nonce")?
            .try_into()
            .map_err(|_| "the note's nonce isn't 12 bytes".to_owned())?;
        let mut sealed = part("sealed")?;
        let mut link = Link::open(&self.device)?;
        let parent = link.parent()?;
        let item = link.load(parent, &private, &public);
        link.flush(parent);
        let item = item?;
        let wrapping = link.unseal(item);
        link.flush(item);
        let key = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, &wrapping?).map_err(|_| {
                "the TPM gave back something other than the wrapping key".to_owned()
            })?,
        );
        let plain = key
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::empty(),
                &mut sealed,
            )
            .map_err(|_| "the sealed key doesn't open with what the TPM gave back".to_owned())?;
        Ok(plain.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A software TPM for one test, when `swtpm` is installed.
    struct Soft {
        child: std::process::Child,
        dir: tempfile::TempDir,
    }

    impl Soft {
        fn start() -> Option<Self> {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("tpm");
            let child = Command::new("swtpm")
                .arg("socket")
                .arg("--tpm2")
                .arg("--tpmstate")
                .arg(format!("dir={}", dir.path().display()))
                .arg("--server")
                .arg(format!("type=unixio,path={}", socket.display()))
                .arg("--flags")
                .arg("not-need-init,startup-clear")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            for _ in 0..100 {
                if socket.exists() {
                    return Some(Self { child, dir });
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None
        }

        fn tpm(&self) -> Tpm {
            Tpm {
                device: Some(self.dir.path().join("tpm")),
            }
        }
    }

    impl Drop for Soft {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// The commands as a TPM takes them: a key it makes signs what the
    /// key's public half verifies, a secret it seals comes back, and
    /// another TPM opens neither. Runs where `swtpm` is installed.
    #[test]
    fn a_tpm_holds_a_key_and_seals_a_secret_for_itself_alone() {
        let Some(soft) = Soft::start() else {
            eprintln!("swtpm is not installed: the TPM was not tried");
            return;
        };
        let tpm = soft.tpm();
        let (handle, point, signer) = Holder::create(&tpm, "test").unwrap();
        let (again, reopened) = Holder::open(&tpm, &handle).unwrap();
        assert_eq!(point, again);
        for signer in [signer, reopened] {
            let signature = signer.sign(b"what a handshake signs").unwrap();
            ring::signature::UnparsedPublicKey::new(
                &ring::signature::ECDSA_P256_SHA256_FIXED,
                &point,
            )
            .verify(b"what a handshake signs", &signature)
            .unwrap();
        }
        // The blob is not the key: no P-256 scalar of this key is in it
        // in the clear, since the TPM wraps what it gives out.
        let secret = vec![7u8; 138];
        let sealed = Sealer::seal(&tpm, &secret, "test").unwrap();
        assert_eq!(Sealer::unseal(&tpm, &sealed, "").unwrap(), secret);
        assert!(!sealed.values().any(|v| v.contains(&B64.encode(&secret))));

        // Another computer's TPM.
        let other = Soft::start().unwrap();
        assert!(Holder::open(&other.tpm(), &handle).is_err());
        assert!(Sealer::unseal(&other.tpm(), &sealed, "").is_err());
    }
}
