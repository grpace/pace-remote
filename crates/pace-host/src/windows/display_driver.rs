//! Pace Remote's own display driver on this PC: putting it on, taking it
//! off, and saying how it stands (`pace share screens`).
//!
//! The driver (`packaging/windows/driver/`) is user-mode, and it is not
//! signed by Microsoft. Windows installs such a package when its catalog is
//! signed by a certificate this machine trusts, so the install does this,
//! all here on the person's own PC:
//!
//! 1. Copies the driver to a folder only administrators can write, and
//!    makes its catalog there.
//! 2. Makes a signing key that exists only in this process's memory, and a
//!    one-day, code-signing-only certificate for it.
//! 3. Trusts that certificate on this machine, signs the catalog, and has
//!    Windows install the driver.
//! 4. Takes the certificate back out of the trusted stores, and lets the
//!    key end with the process. Windows keeps loading the installed driver
//!    without them, and nothing else can ever be signed with that key.
//!
//! See docs/security.md, "The Display Driver on Windows".

use anyhow::{Context, Result, bail};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    ptr,
};
use windows::{
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_PROB, CR_SUCCESS, DICD_GENERATE_ID,
            DIF_REGISTERDEVICE, DN_HAS_PROBLEM, DN_STARTED, DiUninstallDevice,
            GUID_DEVCLASS_DISPLAY, HDEVINFO, INSTALLFLAG_FORCE, SETUP_DI_GET_CLASS_DEVS_FLAGS,
            SP_DEVINFO_DATA, SPDRP_HARDWAREID, SUOI_FORCEDELETE, SetupDiCallClassInstaller,
            SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW, SetupDiDestroyDeviceInfoList,
            SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetDeviceRegistryPropertyW,
            SetupDiSetDeviceRegistryPropertyW, SetupUninstallOEMInfW,
            UpdateDriverForPlugAndPlayDevicesW,
        },
        Foundation::{FILETIME, FreeLibrary, HANDLE, HLOCAL, HMODULE, HWND, LocalFree, SYSTEMTIME},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            Cryptography::{
                CERT_BASIC_CONSTRAINTS2_INFO, CERT_CONTEXT, CERT_CREATE_SELFSIGN_NO_KEY_INFO,
                CERT_EXTENSION, CERT_EXTENSIONS, CERT_FIND_SHA1_HASH, CERT_KEY_CONTEXT,
                CERT_KEY_CONTEXT_0, CERT_KEY_CONTEXT_PROP_ID, CERT_KEY_SPEC, CERT_OPEN_STORE_FLAGS,
                CERT_QUERY_ENCODING_TYPE, CERT_SHA1_HASH_PROP_ID, CERT_STORE_ADD_REPLACE_EXISTING,
                CERT_STORE_PROV_SYSTEM_W, CERT_SYSTEM_STORE_LOCAL_MACHINE, CERT_X500_NAME_STR,
                CRYPT_ALGORITHM_IDENTIFIER, CRYPT_ENCODE_OBJECT_FLAGS, CRYPT_INTEGER_BLOB,
                CTL_USAGE,
                Catalog::{
                    CRYPTCATMEMBER, CryptCATCDFClose, CryptCATCDFEnumMembersByCDFTagEx,
                    CryptCATCDFOpen,
                },
                CertAddEncodedCertificateToStore, CertCloseStore, CertCreateSelfSignCertificate,
                CertDeleteCertificateFromStore, CertDuplicateCertificateContext,
                CertEnumCertificatesInStore, CertFindCertificateInStore,
                CertFreeCertificateContext, CertGetCertificateContextProperty, CertGetNameStringW,
                CertOpenStore, CertSetCertificateContextProperty, CertStrToNameW,
                CryptEncodeObjectEx, HCERTSTORE, HCRYPTPROV_OR_NCRYPT_KEY_HANDLE,
                MS_KEY_STORAGE_PROVIDER, NCRYPT_FLAGS, NCRYPT_HANDLE, NCRYPT_KEY_HANDLE,
                NCRYPT_LENGTH_PROPERTY, NCRYPT_PROV_HANDLE, NCRYPT_RSA_ALGORITHM,
                NCryptCreatePersistedKey, NCryptFinalizeKey, NCryptFreeObject,
                NCryptOpenStorageProvider, NCryptSetProperty, X509_ASN_ENCODING,
                X509_BASIC_CONSTRAINTS2, X509_ENHANCED_KEY_USAGE, szOID_BASIC_CONSTRAINTS2,
                szOID_ENHANCED_KEY_USAGE, szOID_PKIX_KP_CODE_SIGNING, szOID_RSA_SHA256RSA,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::CreateDirectoryW,
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RegGetValueW},
            SystemInformation::{GetSystemTimeAsFileTime, GetSystemWindowsDirectoryW},
            Time::FileTimeToSystemTime,
        },
    },
    core::{BOOL, HRESULT, PCSTR, PCWSTR, PSTR, PWSTR, s, w},
};

/// The hardware id in the driver's INF.
const HARDWARE_ID: &str = r"Root\PaceRemoteDisplay";
/// The certificate's name, which also finds one an interrupted install
/// left behind.
const CERT_NAME: &str = "Pace Remote Display Driver (this PC only)";
const FILES: [&str; 2] = ["pace-display.dll", "pace-display.inf"];
/// The stores Windows reads when it installs a driver: the certificate as
/// a root, and as a publisher, so it installs without a dialog.
const STORES: [PCWSTR; 2] = [w!("Root"), w!("TrustedPublisher")];

/// What to read before installing, in the words every surface uses.
pub const GUIDANCE: &str = "This adds Pace Remote's display driver, so this PC can add a screen \
                            for a device that opens it: one the size of your phone or tablet, \
                            or a second screen. A screen exists only while a device is using \
                            it.\n\nThe driver is not signed by Microsoft. To let Windows install \
                            it, Pace Remote makes a certificate on this PC, signs the driver \
                            with it, and takes the certificate out of Windows' trusted list \
                            when the install ends. Its private key is never saved, so nothing \
                            else can ever be signed with it.\n\nWindows asks for an \
                            administrator's approval once. Device Manager then lists Pace \
                            Remote Display under Display adapters, as a driver that is not \
                            digitally signed. On a PC with Smart App Control on, Windows may \
                            refuse to run it.\n\nTo remove it, turn it off in Pace Remote under \
                            This Computer, or run `pace share screens --remove` as \
                            administrator.";

/// How the driver stands on this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No device of ours.
    Absent,
    /// Started: a viewer can be given a screen.
    Working,
    /// There, and not running. The number is Windows' Device Manager code.
    Stopped(u32),
}

/// `pace share screens`.
pub fn command(install_it: bool, remove_it: bool, yes: bool) -> Result<()> {
    if !install_it && !remove_it {
        println!("{}", describe());
        return Ok(());
    }
    if !crate::windows::desktop::is_elevated() {
        bail!(
            "changing a display driver needs an administrator: run this in a command prompt \
             opened with Run as Administrator, or use Add Screens on This Computer in the app"
        );
    }
    if remove_it {
        remove()?;
        println!("The display driver and its certificate are gone from this PC.");
        return Ok(());
    }
    if !yes {
        println!("{GUIDANCE}\n");
        print!("Install it? [y/N] ");
        std::io::Write::flush(&mut std::io::stdout())?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Nothing was changed.");
            return Ok(());
        }
    }
    install()?;
    println!(
        "The display driver is installed. A device that opens this PC can now ask for a screen \
         of its own. To remove it: pace share screens --remove"
    );
    Ok(())
}

/// One line on how the driver stands, for `pace share screens` and the
/// doctor.
pub fn describe() -> String {
    match state() {
        State::Absent => "Not installed. It is optional: without it, a device sees this PC's \
                          own screens. To add it: pace share screens --install"
            .to_owned(),
        State::Working => {
            "Installed and running. To remove it: pace share screens --remove".to_owned()
        }
        State::Stopped(code) => format!(
            "Installed, but Windows is not running it (Device Manager code {code}). {}",
            if smart_app_control() == 1 {
                "Smart App Control is on, and it blocks drivers Microsoft has not signed."
            } else {
                "Remove it and install it again: pace share screens --remove, then --install"
            }
        ),
    }
}

/// Windows' Smart App Control: 0 off, 1 on, 2 evaluating.
pub fn smart_app_control() -> u32 {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the strings are constants, and `value` is a u32 whose size
    // is given; the call writes no more than that.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SYSTEM\CurrentControlSet\Control\CI\Policy"),
            w!("VerifiedAndReputablePolicyState"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    if read.is_ok() { value } else { 0 }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

// ---- Finding the device ------------------------------------------------------

/// The devices of the display class, freed when dropped.
struct Devices(HDEVINFO);

impl Devices {
    fn all() -> Result<Self> {
        // SAFETY: the class id is a constant; no flags means every device
        // of the class, also one that is not running.
        let set = unsafe {
            SetupDiGetClassDevsW(
                Some(&GUID_DEVCLASS_DISPLAY),
                PCWSTR::null(),
                None,
                SETUP_DI_GET_CLASS_DEVS_FLAGS(0),
            )
        }
        .context("Windows would not list its display devices")?;
        Ok(Self(set))
    }

    /// The driver's devices in this list.
    fn ours(&self) -> Vec<SP_DEVINFO_DATA> {
        let mut found = Vec::new();
        for index in 0.. {
            let mut info = SP_DEVINFO_DATA {
                cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
                ..Default::default()
            };
            // SAFETY: `info` has its size set and the set is live.
            if unsafe { SetupDiEnumDeviceInfo(self.0, index, &mut info) }.is_err() {
                break;
            }
            let mut ids = [0u8; 1024];
            // SAFETY: the buffer's length goes with it; `info` is from
            // this set.
            let read = unsafe {
                SetupDiGetDeviceRegistryPropertyW(
                    self.0,
                    &info,
                    SPDRP_HARDWAREID,
                    None,
                    Some(&mut ids),
                    None,
                )
            };
            if read.is_ok() && names_ours(&ids) {
                found.push(info);
            }
        }
        found
    }
}

impl Drop for Devices {
    fn drop(&mut self) {
        // SAFETY: made by this value, destroyed once.
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

/// Whether a list of hardware ids (UTF-16, NUL-separated) holds ours.
fn names_ours(bytes: &[u8]) -> bool {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    units
        .split(|&c| c == 0)
        .any(|id| String::from_utf16_lossy(id).eq_ignore_ascii_case(HARDWARE_ID))
}

/// How the driver stands now. Needs no administrator.
pub fn state() -> State {
    let Ok(devices) = Devices::all() else {
        return State::Absent;
    };
    let ours = devices.ours();
    let Some(info) = ours.first() else {
        return State::Absent;
    };
    let mut status = CM_DEVNODE_STATUS_FLAGS(0);
    let mut problem = CM_PROB(0);
    // SAFETY: both out-values are live; the device number is from Windows.
    let asked = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, info.DevInst, 0) };
    if asked != CR_SUCCESS {
        return State::Stopped(0);
    }
    if status.0 & DN_HAS_PROBLEM.0 != 0 {
        State::Stopped(problem.0)
    } else if status.0 & DN_STARTED.0 != 0 {
        State::Working
    } else {
        State::Stopped(0)
    }
}

// ---- A folder only administrators write --------------------------------------

struct Staging(PathBuf);

impl Staging {
    fn make() -> Result<Self> {
        let mut root = [0u16; 260];
        // SAFETY: the buffer's length goes with it.
        let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut root)) } as usize;
        if len == 0 || len >= root.len() {
            bail!("Windows would not say where its folder is");
        }
        let windows = PathBuf::from(String::from_utf16_lossy(&root[..len]));
        // SystemTemp is readable by administrators only. Older Windows 10
        // has none, and its Temp lets nobody else into a folder made with
        // the access below.
        let parent = match windows.join("SystemTemp") {
            p if p.is_dir() => p,
            _ => windows.join("Temp"),
        };
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a constant string; Windows allocates the descriptor,
        // which is freed below.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                w!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)"),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .context("couldn't describe a folder only administrators can write")?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = parent.join(format!("pace-remote-driver-{}-{stamp}", std::process::id()));
        let name = wide_path(&dir);
        // SAFETY: `name` is NUL-terminated and `attributes` outlives the
        // call. The call fails if the name is taken, so the folder is ours.
        let made = unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) };
        // SAFETY: allocated above, and nothing refers to it anymore.
        unsafe { LocalFree(Some(HLOCAL(sd.0))) };
        made.with_context(|| format!("couldn't make {}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where the driver's files are: beside the programs.
fn source() -> Result<PathBuf> {
    let exe = std::env::current_exe().context("can't tell where this program is")?;
    let dir = exe
        .parent()
        .context("can't tell where this program is")?
        .to_path_buf();
    if let Some(missing) = FILES.iter().find(|f| !dir.join(f).is_file()) {
        bail!(
            "this copy of Pace Remote has no display driver ({} is missing from {}). The \
             installer from the project's releases includes it; a build from source makes \
             it with scripts/build-windows-driver.sh, and one packaged with --no-driver \
             leaves it out",
            missing,
            dir.display()
        );
    }
    Ok(dir)
}

// ---- The catalog ---------------------------------------------------------------

/// Makes `pace-display.cat` in `dir`, holding the hash of each file.
fn make_catalog(dir: &Path) -> Result<PathBuf> {
    let at = dir.display();
    let mut definition = format!(
        "[CatalogHeader]\r\nName=pace-display.cat\r\nResultDir={at}\r\nPublicVersion=0x0000001\r\n\
         EncodingType=0x00010001\r\nCatalogVersion=2\r\nHashAlgorithms=SHA256\r\n\
         CATATTR1=0x10010001:OSAttr:2:10.0\r\n\r\n[CatalogFiles]\r\n"
    );
    for file in FILES {
        definition.push_str(&format!("<hash>{file}={at}\\{file}\r\n"));
    }
    let definition_file = dir.join("pace-display.cdf");
    std::fs::write(&definition_file, definition).context("couldn't write the catalog's list")?;
    let name = wide_path(&definition_file);
    // SAFETY: `name` is NUL-terminated, and no callback is passed.
    let cdf = unsafe { CryptCATCDFOpen(PCWSTR(name.as_ptr()), None) };
    if cdf.is_null() {
        bail!("Windows would not start the driver's catalog");
    }
    let mut member: *const CRYPTCATMEMBER = ptr::null();
    let mut tag = PWSTR::null();
    let mut members = 0;
    loop {
        // SAFETY: `cdf` is open, `tag` is what the last call returned (or
        // null to start), and `member` is where the call keeps its place.
        tag = unsafe {
            CryptCATCDFEnumMembersByCDFTagEx(cdf, tag, None, &raw mut member, true, ptr::null())
        };
        if tag.is_null() {
            break;
        }
        members += 1;
    }
    // SAFETY: opened above, closed once. Closing writes the catalog.
    let closed = unsafe { CryptCATCDFClose(cdf) };
    let catalog = dir.join("pace-display.cat");
    if !closed.as_bool() || members != FILES.len() || !catalog.is_file() {
        bail!("Windows could not make the driver's catalog ({members} files hashed)");
    }
    Ok(catalog)
}

// ---- The key and certificate ---------------------------------------------------

/// A key that exists only in this process, and its certificate.
struct Signer {
    key: NCRYPT_KEY_HANDLE,
    cert: *const CERT_CONTEXT,
}

impl Drop for Signer {
    fn drop(&mut self) {
        // SAFETY: both were made by `Signer::make` and are freed once. The
        // key was never given a name, so freeing it is the end of it.
        unsafe {
            let _ = CertFreeCertificateContext(Some(self.cert));
            let _ = NCryptFreeObject(NCRYPT_HANDLE(self.key.0));
        }
    }
}

/// Encodes `info` as the structure `kind` names.
fn encoded(kind: PCSTR, info: *const c_void) -> Result<Vec<u8>> {
    let mut size = 0u32;
    // SAFETY: `info` points at the structure `kind` names; with no output
    // buffer the call only measures.
    unsafe {
        CryptEncodeObjectEx(
            X509_ASN_ENCODING,
            kind,
            info,
            CRYPT_ENCODE_OBJECT_FLAGS(0),
            None,
            None,
            &mut size,
        )
    }?;
    let mut out = vec![0u8; size as usize];
    // SAFETY: as above, into a buffer of the size measured.
    unsafe {
        CryptEncodeObjectEx(
            X509_ASN_ENCODING,
            kind,
            info,
            CRYPT_ENCODE_OBJECT_FLAGS(0),
            None,
            Some(out.as_mut_ptr().cast()),
            &mut size,
        )
    }?;
    out.truncate(size as usize);
    Ok(out)
}

/// `FILETIME` ticks from now, as a `SYSTEMTIME`.
fn time_from_now(seconds: i64) -> Result<SYSTEMTIME> {
    // SAFETY: no arguments; it returns the time.
    let now = unsafe { GetSystemTimeAsFileTime() };
    let ticks = ((now.dwHighDateTime as u64) << 32 | now.dwLowDateTime as u64)
        .wrapping_add_signed(seconds * 10_000_000);
    let then = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut out = SYSTEMTIME::default();
    // SAFETY: both are live structures of the right type.
    unsafe { FileTimeToSystemTime(&then, &mut out) }.context("couldn't work out a date")?;
    Ok(out)
}

impl Signer {
    fn make() -> Result<Self> {
        let mut provider = NCRYPT_PROV_HANDLE::default();
        let mut key = NCRYPT_KEY_HANDLE::default();
        // SAFETY: the out-handles are live. No key name is given, which is
        // what makes the key ephemeral: it is in this process's memory (and
        // the key isolation service's) and is never written to disk.
        unsafe {
            NCryptOpenStorageProvider(&mut provider, MS_KEY_STORAGE_PROVIDER, 0)?;
            let made = NCryptCreatePersistedKey(
                provider,
                &mut key,
                NCRYPT_RSA_ALGORITHM,
                PCWSTR::null(),
                CERT_KEY_SPEC(0),
                NCRYPT_FLAGS(0),
            );
            let _ = NCryptFreeObject(NCRYPT_HANDLE(provider.0));
            made?;
            let bits = 3072u32.to_le_bytes();
            if let Err(e) = NCryptSetProperty(
                NCRYPT_HANDLE(key.0),
                NCRYPT_LENGTH_PROPERTY,
                &bits,
                NCRYPT_FLAGS(0),
            )
            .and_then(|()| NCryptFinalizeKey(key, NCRYPT_FLAGS(0)))
            {
                let _ = NCryptFreeObject(NCRYPT_HANDLE(key.0));
                return Err(e).context("couldn't make a signing key");
            }
        }
        let made = Self::certificate(key);
        match made {
            Ok(cert) => Ok(Self { key, cert }),
            Err(e) => {
                // SAFETY: made above and not used by anything else.
                let _ = unsafe { NCryptFreeObject(NCRYPT_HANDLE(key.0)) };
                Err(e)
            }
        }
    }

    fn certificate(key: NCRYPT_KEY_HANDLE) -> Result<*const CERT_CONTEXT> {
        let subject = wide(&format!("CN=\"{CERT_NAME}\""));
        let mut size = 0u32;
        // SAFETY: `subject` is NUL-terminated; with no buffer the call
        // only measures.
        unsafe {
            CertStrToNameW(
                X509_ASN_ENCODING,
                PCWSTR(subject.as_ptr()),
                CERT_X500_NAME_STR,
                None,
                None,
                &mut size,
                None,
            )
        }?;
        let mut name = vec![0u8; size as usize];
        // SAFETY: as above, into a buffer of the size measured.
        unsafe {
            CertStrToNameW(
                X509_ASN_ENCODING,
                PCWSTR(subject.as_ptr()),
                CERT_X500_NAME_STR,
                None,
                Some(name.as_mut_ptr()),
                &mut size,
                None,
            )
        }?;
        let name_blob = CRYPT_INTEGER_BLOB {
            cbData: size,
            pbData: name.as_mut_ptr(),
        };

        // Signing code and nothing else, and no authority over others.
        let mut usage_oid = PSTR(szOID_PKIX_KP_CODE_SIGNING.0.cast_mut());
        let usage = CTL_USAGE {
            cUsageIdentifier: 1,
            rgpszUsageIdentifier: &mut usage_oid,
        };
        let mut usage_bytes = encoded(X509_ENHANCED_KEY_USAGE, (&raw const usage).cast())?;
        let basic = CERT_BASIC_CONSTRAINTS2_INFO::default();
        let mut basic_bytes = encoded(X509_BASIC_CONSTRAINTS2, (&raw const basic).cast())?;
        let mut extensions = [
            CERT_EXTENSION {
                pszObjId: PSTR(szOID_ENHANCED_KEY_USAGE.0.cast_mut()),
                fCritical: true.into(),
                Value: CRYPT_INTEGER_BLOB {
                    cbData: usage_bytes.len() as u32,
                    pbData: usage_bytes.as_mut_ptr(),
                },
            },
            CERT_EXTENSION {
                pszObjId: PSTR(szOID_BASIC_CONSTRAINTS2.0.cast_mut()),
                fCritical: true.into(),
                Value: CRYPT_INTEGER_BLOB {
                    cbData: basic_bytes.len() as u32,
                    pbData: basic_bytes.as_mut_ptr(),
                },
            },
        ];
        let list = CERT_EXTENSIONS {
            cExtension: extensions.len() as u32,
            rgExtension: extensions.as_mut_ptr(),
        };
        let algorithm = CRYPT_ALGORITHM_IDENTIFIER {
            pszObjId: PSTR(szOID_RSA_SHA256RSA.0.cast_mut()),
            ..Default::default()
        };
        // A little in the past, for a clock that moves while this runs.
        let start = time_from_now(-3600)?;
        let end = time_from_now(24 * 3600)?;
        // SAFETY: every pointer is to a live local above; the key is
        // finalized.
        let cert = unsafe {
            CertCreateSelfSignCertificate(
                Some(HCRYPTPROV_OR_NCRYPT_KEY_HANDLE(key.0)),
                &name_blob,
                // The key has no name to record, and none should be.
                CERT_CREATE_SELFSIGN_NO_KEY_INFO,
                None,
                Some(&algorithm),
                Some(&start),
                Some(&end),
                Some(&list),
            )
        };
        if cert.is_null() {
            return Err(windows::core::Error::from_thread())
                .context("Windows would not make the certificate");
        }
        // Tells the signing code which key goes with the certificate. This
        // property is never saved with a certificate.
        let context = CERT_KEY_CONTEXT {
            cbSize: size_of::<CERT_KEY_CONTEXT>() as u32,
            Anonymous: CERT_KEY_CONTEXT_0 { hNCryptKey: key },
            dwKeySpec: CERT_NCRYPT_KEY_SPEC,
        };
        // SAFETY: `cert` is live, and the call copies the structure. The
        // no-free flag leaves the key to `Signer`, which frees it.
        let linked = unsafe {
            CertSetCertificateContextProperty(
                cert,
                CERT_KEY_CONTEXT_PROP_ID,
                CERT_STORE_NO_CRYPT_RELEASE_FLAG,
                Some((&raw const context).cast()),
            )
        };
        if let Err(e) = linked {
            // SAFETY: made above.
            let _ = unsafe { CertFreeCertificateContext(Some(cert)) };
            return Err(e).context("couldn't give the certificate its key");
        }
        Ok(cert)
    }

    /// The certificate's bytes, which hold nothing private.
    fn public(&self) -> &[u8] {
        // SAFETY: `cert` is live for as long as `self`, and Windows keeps
        // these bytes with it.
        unsafe {
            let cert = &*self.cert;
            std::slice::from_raw_parts(cert.pbCertEncoded, cert.cbCertEncoded as usize)
        }
    }

    /// Signs `file` (a catalog) with this key.
    fn sign(&self, file: &Path) -> Result<()> {
        #[repr(C)]
        struct FileInfo {
            size: u32,
            name: PCWSTR,
            file: HANDLE,
        }
        #[repr(C)]
        struct SubjectInfo {
            size: u32,
            index: *mut u32,
            choice: u32,
            file: *const FileInfo,
        }
        #[repr(C)]
        struct StoreInfo {
            size: u32,
            cert: *const CERT_CONTEXT,
            policy: u32,
            store: HCERTSTORE,
        }
        #[repr(C)]
        struct SignerCert {
            size: u32,
            choice: u32,
            store: *const StoreInfo,
            hwnd: HWND,
        }
        #[repr(C)]
        struct SignatureInfo {
            size: u32,
            hash: u32,
            attributes: u32,
            authcode: *const c_void,
            authenticated: *const c_void,
            unauthenticated: *const c_void,
        }
        type SignerSign = unsafe extern "system" fn(
            *const SubjectInfo,
            *const SignerCert,
            *const SignatureInfo,
            *const c_void,
            PCWSTR,
            *const c_void,
            *const c_void,
        ) -> HRESULT;
        const SIGNER_SUBJECT_FILE: u32 = 1;
        const SIGNER_CERT_STORE: u32 = 2;
        const SIGNER_CERT_POLICY_CHAIN: u32 = 2;
        const SIGNER_NO_ATTR: u32 = 0;
        const CALG_SHA_256: u32 = 0x800c;

        // SAFETY: a system library, by name, from System32 only.
        let library: HMODULE =
            unsafe { LoadLibraryExW(w!("mssign32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .context("Windows' signing library would not load")?;
        // SAFETY: `library` is loaded; the name is a constant.
        let found = unsafe { GetProcAddress(library, s!("SignerSign")) };
        let result = (|| {
            let found = found.context("Windows' signing library has no SignerSign")?;
            // SAFETY: SignerSign has this documented signature.
            let sign: SignerSign = unsafe { std::mem::transmute(found) };
            let name = wide_path(file);
            let file_info = FileInfo {
                size: size_of::<FileInfo>() as u32,
                name: PCWSTR(name.as_ptr()),
                file: HANDLE::default(),
            };
            let mut index = 0u32;
            let subject = SubjectInfo {
                size: size_of::<SubjectInfo>() as u32,
                index: &mut index,
                choice: SIGNER_SUBJECT_FILE,
                file: &file_info,
            };
            let store = StoreInfo {
                size: size_of::<StoreInfo>() as u32,
                cert: self.cert,
                policy: SIGNER_CERT_POLICY_CHAIN,
                store: HCERTSTORE::default(),
            };
            let signer = SignerCert {
                size: size_of::<SignerCert>() as u32,
                choice: SIGNER_CERT_STORE,
                store: &store,
                hwnd: HWND::default(),
            };
            let signature = SignatureInfo {
                size: size_of::<SignatureInfo>() as u32,
                hash: CALG_SHA_256,
                attributes: SIGNER_NO_ATTR,
                authcode: ptr::null(),
                authenticated: ptr::null(),
                unauthenticated: ptr::null(),
            };
            // SAFETY: every structure above is live for the call and laid
            // out as `mssign32` documents; the rest are optional.
            unsafe {
                sign(
                    &subject,
                    &signer,
                    &signature,
                    ptr::null(),
                    PCWSTR::null(),
                    ptr::null(),
                    ptr::null(),
                )
            }
            .ok()
            .context("Windows would not sign the driver's catalog")
        })();
        // SAFETY: loaded above; nothing from it is used after this.
        let _ = unsafe { FreeLibrary(library) };
        result
    }
}

const CERT_NCRYPT_KEY_SPEC: u32 = 0xffff_ffff;
const CERT_STORE_NO_CRYPT_RELEASE_FLAG: u32 = 1;

// ---- Trust, for the length of the install --------------------------------------

fn machine_store(name: PCWSTR) -> Result<HCERTSTORE> {
    // SAFETY: `name` is a constant, NUL-terminated store name.
    unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            CERT_QUERY_ENCODING_TYPE(0),
            None,
            CERT_OPEN_STORE_FLAGS(CERT_SYSTEM_STORE_LOCAL_MACHINE),
            Some(name.0.cast()),
        )
    }
    .context("Windows would not open this machine's certificate store")
}

/// The certificate in this machine's stores, until dropped.
struct Trusted {
    thumbprint: [u8; 20],
}

impl Trusted {
    fn add(signer: &Signer) -> Result<Self> {
        let mut thumbprint = [0u8; 20];
        let mut size = thumbprint.len() as u32;
        // SAFETY: the buffer's size goes with it.
        unsafe {
            CertGetCertificateContextProperty(
                signer.cert,
                CERT_SHA1_HASH_PROP_ID,
                Some(thumbprint.as_mut_ptr().cast()),
                &mut size,
            )
        }
        .context("couldn't read the certificate's thumbprint")?;
        let trusted = Self { thumbprint };
        let bytes = signer.public();
        for name in STORES {
            let store = machine_store(name)?;
            // SAFETY: the bytes are a whole encoded certificate. Added from
            // its bytes, so no property of the key comes along.
            let added = unsafe {
                CertAddEncodedCertificateToStore(
                    Some(store),
                    X509_ASN_ENCODING,
                    bytes,
                    CERT_STORE_ADD_REPLACE_EXISTING,
                    None,
                )
            };
            // SAFETY: opened above, closed once.
            let _ = unsafe { CertCloseStore(Some(store), 0) };
            added.context("couldn't add the certificate to this machine's store")?;
        }
        Ok(trusted)
    }
}

impl Drop for Trusted {
    fn drop(&mut self) {
        for name in STORES {
            let Ok(store) = machine_store(name) else {
                continue;
            };
            let blob = CRYPT_INTEGER_BLOB {
                cbData: self.thumbprint.len() as u32,
                pbData: self.thumbprint.as_mut_ptr(),
            };
            // SAFETY: the hash blob is live; a found context is handed to
            // the delete call, which frees it.
            unsafe {
                let found = CertFindCertificateInStore(
                    store,
                    X509_ASN_ENCODING,
                    0,
                    CERT_FIND_SHA1_HASH,
                    Some((&raw const blob).cast()),
                    None,
                );
                if !found.is_null() {
                    let _ = CertDeleteCertificateFromStore(found);
                }
                let _ = CertCloseStore(Some(store), 0);
            }
        }
    }
}

/// Removes every certificate of ours from the machine's stores: what an
/// install that was cut off could have left. Returns how many are left.
fn sweep_certificates() -> usize {
    let mut left = 0;
    for name in STORES {
        let Ok(store) = machine_store(name) else {
            continue;
        };
        let mut doomed = Vec::new();
        let mut at: *mut CERT_CONTEXT = ptr::null_mut();
        loop {
            // SAFETY: `at` is the last context or null; the call frees it
            // and returns the next.
            at = unsafe {
                CertEnumCertificatesInStore(store, (!at.is_null()).then_some(at.cast_const()))
            };
            if at.is_null() {
                break;
            }
            let mut text = [0u16; 128];
            // SAFETY: `at` is live and the buffer's length goes with it.
            let len = unsafe {
                CertGetNameStringW(at, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut text))
            } as usize;
            let shown = String::from_utf16_lossy(&text[..len.saturating_sub(1)]);
            if shown == CERT_NAME {
                // SAFETY: a new reference to a live context, for the delete
                // call below, which frees it.
                doomed.push(unsafe { CertDuplicateCertificateContext(Some(at)) });
            }
        }
        for cert in doomed {
            // SAFETY: from the duplicate above; the call frees it.
            if unsafe { CertDeleteCertificateFromStore(cert) }.is_err() {
                left += 1;
            }
        }
        // SAFETY: opened above, closed once.
        let _ = unsafe { CertCloseStore(Some(store), 0) };
    }
    left
}

const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;

// ---- Install and remove --------------------------------------------------------

fn make_device() -> Result<()> {
    // SAFETY: the class id is a constant.
    let set = unsafe { SetupDiCreateDeviceInfoList(Some(&GUID_DEVCLASS_DISPLAY), None) }
        .context("Windows would not start a device list")?;
    let list = Devices(set);
    let mut info = SP_DEVINFO_DATA {
        cbSize: size_of::<SP_DEVINFO_DATA>() as u32,
        ..Default::default()
    };
    let ids: Vec<u8> = HARDWARE_ID
        .encode_utf16()
        .chain([0, 0])
        .flat_map(u16::to_le_bytes)
        .collect();
    // SAFETY: the set is live, the strings are constants and `info` has its
    // size set; the id list ends in two NULs as the property requires.
    unsafe {
        SetupDiCreateDeviceInfoW(
            list.0,
            w!("Display"),
            &GUID_DEVCLASS_DISPLAY,
            PCWSTR::null(),
            None,
            DICD_GENERATE_ID,
            Some(&mut info),
        )
        .context("Windows would not make the device")?;
        SetupDiSetDeviceRegistryPropertyW(list.0, &mut info, SPDRP_HARDWAREID, Some(&ids))
            .context("Windows would not name the device")?;
        SetupDiCallClassInstaller(DIF_REGISTERDEVICE, list.0, Some(&info))
            .context("Windows would not register the device")?;
    }
    Ok(())
}

/// Puts the driver on this PC. Needs an administrator.
pub fn install() -> Result<()> {
    let from = source()?;
    sweep_certificates();
    let staging = Staging::make()?;
    for file in FILES {
        std::fs::copy(from.join(file), staging.0.join(file))
            .with_context(|| format!("couldn't copy {file}"))?;
    }
    let catalog = make_catalog(&staging.0)?;
    let signer = Signer::make()?;
    // Trusted before signing, so the signature's chain can be built; out
    // again when this function ends, however it ends.
    let trusted = Trusted::add(&signer)?;
    signer.sign(&catalog)?;

    let had_device = !Devices::all()?.ours().is_empty();
    if !had_device {
        make_device()?;
    }
    let inf = wide_path(&staging.0.join("pace-display.inf"));
    let hardware = wide(HARDWARE_ID);
    let mut reboot = BOOL(0);
    // SAFETY: both strings are NUL-terminated, and `reboot` is live.
    let installed = unsafe {
        UpdateDriverForPlugAndPlayDevicesW(
            None,
            PCWSTR(hardware.as_ptr()),
            PCWSTR(inf.as_ptr()),
            INSTALLFLAG_FORCE,
            Some(&mut reboot),
        )
    };
    drop(trusted);
    drop(signer);
    if let Err(e) = installed {
        if !had_device {
            let _ = remove();
        }
        return Err(e).context("Windows would not install the driver");
    }

    // Windows starts the device in the background.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        match state() {
            State::Working => return Ok(()),
            State::Stopped(code) if std::time::Instant::now() >= deadline => {
                let why = if smart_app_control() == 1 {
                    "Smart App Control is on, and it blocks drivers Microsoft has not signed"
                } else {
                    "see Device Manager for details"
                };
                let _ = remove();
                bail!(
                    "Windows installed the driver but would not run it (Device Manager code \
                     {code}): {why}. It was removed again"
                );
            }
            State::Absent if std::time::Instant::now() >= deadline => {
                bail!("Windows did not keep the device it was asked to make");
            }
            _ => std::thread::sleep(std::time::Duration::from_millis(200)),
        }
    }
}

/// The driver's packages in Windows' driver store, by their `oem*.inf` name.
fn packages() -> Vec<PathBuf> {
    let mut root = [0u16; 260];
    // SAFETY: the buffer's length goes with it.
    let len = unsafe { GetSystemWindowsDirectoryW(Some(&mut root)) } as usize;
    let inf = PathBuf::from(String::from_utf16_lossy(&root[..len])).join("INF");
    let Ok(entries) = std::fs::read_dir(inf) else {
        return Vec::new();
    };
    let needle = HARDWARE_ID.to_ascii_lowercase();
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            name.starts_with("oem")
                && name.ends_with(".inf")
                && std::fs::read(p)
                    .map(|b| {
                        String::from_utf8_lossy(&b)
                            .to_ascii_lowercase()
                            .contains(&needle)
                    })
                    .unwrap_or(false)
        })
        .collect()
}

/// Takes the driver, its device and any certificate of ours off this PC.
pub fn remove() -> Result<()> {
    let devices = Devices::all()?;
    for info in devices.ours() {
        // SAFETY: `info` is from this live set. Removing the device ends
        // its monitors.
        unsafe { DiUninstallDevice(HWND::default(), devices.0, &info, 0, None) }
            .context("Windows would not remove the device")?;
    }
    drop(devices);
    let mut stuck = Vec::new();
    for package in packages() {
        let Some(name) = package.file_name() else {
            continue;
        };
        let name_wide = wide(&name.to_string_lossy());
        // SAFETY: NUL-terminated, and the reserved argument is empty.
        let gone =
            unsafe { SetupUninstallOEMInfW(PCWSTR(name_wide.as_ptr()), SUOI_FORCEDELETE, None) };
        if !gone.as_bool() {
            stuck.push(name.to_string_lossy().into_owned());
        }
    }
    let certificates = sweep_certificates();
    if !stuck.is_empty() {
        bail!(
            "Windows kept the driver package {}: run pnputil /delete-driver with that name as \
             administrator",
            stuck.join(", ")
        );
    }
    if certificates > 0 {
        bail!("{certificates} of the driver's certificates could not be removed");
    }
    Ok(())
}
