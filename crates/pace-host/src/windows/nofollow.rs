//! Moving files as an administrator between folders a less privileged
//! account can change: the service's folder, which its owner may write,
//! and the owner's own profile. Such an account can put a junction where a
//! folder was, or give one file a second name in a place it could not
//! read, and an administrator who followed either would read or write
//! where that account chose.
//!
//! So nothing here follows a link. Each folder on the way is opened so
//! that it cannot be renamed or deleted while the copy runs (no
//! `FILE_SHARE_DELETE`), and refused if it is a junction or a symbolic
//! link; each file is opened without following a link, refused if it is
//! one or has another name, and read from the handle that was checked; and
//! each copy is a new file, never an old one written over.
//!
//! Files are read with backup intent (SeBackupPrivilege, which
//! administrators and SYSTEM hold): a key file is readable by its user
//! alone, and the administrator installing a service may be another
//! account than its owner. That reads past a file's access list, never
//! past a link: the checks above are what keep it to the folders named.

use anyhow::{Context, bail};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HLOCAL, LUID, LocalFree},
        Security::{
            ACL, AdjustTokenPrivileges,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1, SE_FILE_OBJECT, SetSecurityInfo,
            },
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl, GetSecurityDescriptorOwner,
            LookupAccountNameW, LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION,
            PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_PRIVILEGE_ENABLED,
            SECURITY_ATTRIBUTES, SID_NAME_USE, SidTypeUser, TOKEN_ADJUST_PRIVILEGES,
            TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, GetFileInformationByHandle,
        },
        System::{
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{PCWSTR, PWSTR, w},
};

const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const READ_CONTROL: u32 = 0x2_0000;
const WRITE_DAC: u32 = 0x4_0000;
const WRITE_OWNER: u32 = 0x8_0000;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Tells Windows to refuse, for this whole process, any path that leads
/// through a filesystem junction an account that is not an administrator
/// made (RedirectionGuard: `ProcessRedirectionTrustPolicy` with
/// `EnforceRedirectionTrust`, Windows 8.1 and later). The service runs as
/// the system account and reads and writes folders its owner may change,
/// so this is the floor under every check here: where a path is not
/// checked, Windows itself refuses to follow the redirection. Older
/// Windows, or a system that does not take it, leaves the checks alone to
/// do the work.
pub fn refuse_other_accounts_junctions() {
    use windows::Win32::System::Threading::{
        ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy,
    };
    // `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY`, whose first bit is
    // `EnforceRedirectionTrust`.
    let policy: u32 = 1;
    // SAFETY: the policy structure this kind takes is one u32, passed by
    // pointer with its size.
    let set = unsafe {
        SetProcessMitigationPolicy(
            ProcessRedirectionTrustPolicy,
            (&raw const policy).cast(),
            size_of::<u32>(),
        )
    };
    match set {
        Ok(()) => tracing::debug!("this process does not follow other accounts' junctions"),
        Err(e) => tracing::debug!("Windows did not take RedirectionGuard for this process: {e}"),
    }
}

/// What is said when a link is found where a plain file or folder should
/// be: nothing was moved.
fn link_found(path: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "{} is a link to another place (a junction or a symbolic link), or a file with a \
         second name elsewhere (a hard link). Pace Remote moves only plain files and folders \
         as an administrator, so nothing was moved: remove it, then try again",
        path.display()
    )
}

/// Opens the folder at `path`, refusing it if it is a link, so that it can
/// be neither renamed nor deleted while the handle lives. `owner` also asks
/// for the right to give it an owner.
pub fn pin(path: &Path, owner: bool) -> anyhow::Result<File> {
    allow_privileges();
    let dir = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | if owner { WRITE_OWNER } else { 0 })
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let attributes = dir.metadata()?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(link_found(path));
    }
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        bail!("{} is not a folder", path.display());
    }
    Ok(dir)
}

/// Pins `root` and each folder below it named in `steps`, in order, and
/// returns the handles: while they live, the path from `root` to the last
/// one leads where it led when it was checked.
pub fn pin_path(root: &Path, steps: &[&str]) -> anyhow::Result<(PathBuf, Vec<File>)> {
    let mut pins = vec![pin(root, false)?];
    let mut path = root.to_path_buf();
    for step in steps {
        path.push(step);
        pins.push(pin(&path, false)?);
    }
    Ok((path, pins))
}

/// Opens a file to read, refusing a link and a file with a second name,
/// and returns the handle it checked.
pub fn open_plain(path: &Path) -> anyhow::Result<File> {
    allow_privileges();
    // Others may go on reading and writing it; nobody may rename or delete
    // it while it is copied. Backup intent reads it whoever's it is.
    let file = OpenOptions::new()
        .access_mode(GENERIC_READ)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: a live handle of this process and an out-pointer to a local.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .with_context(|| format!("cannot read what {} is", path.display()))?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0
        || info.nNumberOfLinks != 1
    {
        return Err(link_found(path));
    }
    Ok(file)
}

/// How [`copy_tree`] copies.
#[derive(Clone, Copy)]
pub struct Copy<'a> {
    /// When given, only these names are copied from the folder itself
    /// (files or folders); what is below them is copied whole.
    pub only: Option<&'a [&'a str]>,
    /// The account each copy is made private to (its owner and the only
    /// entry of its access list), and each new folder owned by; `None`
    /// leaves both to what the folder above passes on.
    pub private_to: Option<&'a str>,
    /// Names that are not copied, files and folders alike.
    pub skip: &'a [&'a str],
}

impl Copy<'_> {
    fn takes(&self, name: &std::ffi::OsStr) -> bool {
        let named = |list: &[&str]| list.iter().any(|n| name.eq_ignore_ascii_case(n));
        !named(self.skip) && self.only.is_none_or(named)
    }

    /// The same, for what is inside a folder this one takes.
    fn within(&self) -> Self {
        Self {
            only: None,
            ..*self
        }
    }
}

/// Copies the folder `from` into `to` (made if missing), files and
/// folders below it, without following a link. A file already at its
/// place in `to` is left alone and named in `kept`; every file made is
/// named in `made`, so a caller can take them away again if a later step
/// fails. The caller pins the folders above both.
pub fn copy_tree(
    from: &Path,
    to: &Path,
    copy: &Copy,
    kept: &mut Vec<String>,
    made: &mut Vec<PathBuf>,
) -> anyhow::Result<()> {
    let _from = pin(from, false)?;
    let created = match fs::create_dir(to) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e).with_context(|| format!("cannot create {}", to.display())),
    };
    let pinned = pin(to, created && copy.private_to.is_some())?;
    if created && let Some(account) = copy.private_to {
        // Best effort: the account has the folder's access through the
        // list above it either way.
        let _ = secure(&pinned, account, false);
    }
    for entry in fs::read_dir(from).with_context(|| format!("cannot read {}", from.display()))? {
        let entry = entry?;
        if !copy.takes(&entry.file_name()) {
            continue;
        }
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        let meta = fs::symlink_metadata(&source)?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(link_found(&source));
        }
        if meta.is_dir() {
            copy_tree(&source, &target, &copy.within(), kept, made)?;
            continue;
        }
        if fs::symlink_metadata(&target).is_ok() {
            kept.push(target.display().to_string());
            continue;
        }
        let mut reader = open_plain(&source)?;
        let mut writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .access_mode(GENERIC_WRITE | READ_CONTROL | WRITE_DAC | WRITE_OWNER)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&target)
            .with_context(|| format!("cannot create {}", target.display()))?;
        made.push(target.clone());
        io::copy(&mut reader, &mut writer)
            .with_context(|| format!("cannot copy {} to {}", source.display(), target.display()))?;
        if let Some(account) = copy.private_to {
            secure(&writer, account, true)
                .with_context(|| format!("cannot make {} private", target.display()))?;
        }
        writer.sync_all()?;
    }
    Ok(())
}

/// Makes the object behind `handle` the account's (`sid`), and with
/// `private`, gives it an access list of that account alone, as the
/// programs make a key file (`pace_network::winacl::write_private`).
fn secure(file: &File, sid: &str, private: bool) -> anyhow::Result<()> {
    allow_privileges();
    let sddl = if private {
        format!("O:{sid}D:P(A;;FA;;;{sid})")
    } else {
        format!("O:{sid}")
    };
    with_descriptor(&sddl, |sd| {
        let (mut owner, mut dacl) = (PSID::default(), std::ptr::null_mut::<ACL>());
        let (mut defaulted, mut present) = (Default::default(), Default::default());
        // SAFETY: a descriptor made from text, alive for the call; the
        // pointers point into it.
        unsafe {
            GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted)?;
            GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted)?;
        }
        let what = if private {
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            OWNER_SECURITY_INFORMATION
        };
        // SAFETY: a live handle opened with WRITE_OWNER (and WRITE_DAC
        // when private), and parts of a live descriptor.
        let rc = unsafe {
            SetSecurityInfo(
                HANDLE(file.as_raw_handle()),
                SE_FILE_OBJECT,
                what,
                Some(owner),
                None,
                private.then_some(dacl.cast_const()),
                None,
            )
        };
        if rc.is_err() {
            if !private {
                return Err(windows::core::Error::from(rc.to_hresult()).into());
            }
            // Setting another account as the owner needs a privilege an
            // administrator holds but may not be given: the access list
            // alone is what decides who may read it.
            // SAFETY: as above.
            let rc = unsafe {
                SetSecurityInfo(
                    HANDLE(file.as_raw_handle()),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    Some(dacl.cast_const()),
                    None,
                )
            };
            if rc.is_err() {
                return Err(windows::core::Error::from(rc.to_hresult()).into());
            }
        }
        Ok(())
    })
}

/// Turns on, once, the privileges that let this process read a file
/// whoever's it is (SeBackupPrivilege, with backup intent) and name
/// another account as a file's owner (SeRestorePrivilege). Administrators
/// and SYSTEM hold both; nothing else here uses them.
fn allow_privileges() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut token = HANDLE::default();
        // SAFETY: this process's pseudo-handle and out-pointers to locals;
        // the token is closed below.
        unsafe {
            if OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )
            .is_err()
            {
                return;
            }
            for name in [w!("SeBackupPrivilege"), w!("SeRestorePrivilege")] {
                let mut luid = LUID::default();
                if LookupPrivilegeValueW(None, name, &mut luid).is_ok() {
                    let mut privileges = TOKEN_PRIVILEGES {
                        PrivilegeCount: 1,
                        ..Default::default()
                    };
                    privileges.Privileges[0].Luid = luid;
                    privileges.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
                    let _ = AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None);
                }
            }
            let _ = windows::Win32::Foundation::CloseHandle(token);
        }
    });
}

/// Runs `with` on a security descriptor made from `sddl`, then frees it.
fn with_descriptor<T>(
    sddl: &str,
    with: impl FnOnce(PSECURITY_DESCRIPTOR) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    let text: Vec<u16> = sddl.encode_utf16().chain([0]).collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated string and an out-pointer; freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(text.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .context("cannot make an access list")?;
    let result = with(sd);
    // SAFETY: allocated by the conversion above, freed once.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    result
}

/// Makes the folder `path`, which must not exist, with the owner and
/// access list `sddl` from the start: there is no moment in which it has
/// the list of the folder around it.
pub fn make_dir(path: &Path, sddl: &str) -> anyhow::Result<()> {
    allow_privileges();
    with_descriptor(sddl, |sd| {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        let name = wide(path);
        // SAFETY: a NUL-terminated path, and attributes whose descriptor
        // lives until after the call.
        unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) }
            .with_context(|| format!("cannot create {}", path.display()))
    })
}

/// The SID of the account called `name` (`DOMAIN\user` or `user`), as
/// `S-1-...` text: a person's account, or an error that says why not.
pub fn account_sid(name: &str) -> anyhow::Result<String> {
    let text: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let (mut sid_len, mut domain_len) = (0u32, 0u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: a size query with no buffers; it fails, filling the sizes.
    let _ = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(text.as_ptr()),
            None,
            &mut sid_len,
            None,
            &mut domain_len,
            &mut kind,
        )
    };
    if sid_len == 0 {
        bail!("Windows knows no account called {name}");
    }
    let mut sid = vec![0u64; (sid_len as usize).div_ceil(8)];
    let mut domain = vec![0u16; domain_len.max(1) as usize];
    // SAFETY: buffers of the sizes Windows asked for.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(text.as_ptr()),
            Some(PSID(sid.as_mut_ptr().cast())),
            &mut sid_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    }
    .with_context(|| format!("Windows knows no account called {name}"))?;
    let mut out = PWSTR::null();
    // SAFETY: the SID just read, and an out-pointer; the text is freed below.
    unsafe { ConvertSidToStringSidW(PSID(sid.as_mut_ptr().cast()), &mut out) }?;
    // SAFETY: Windows returned a NUL-terminated string.
    let sid_text = unsafe { out.to_string() }.unwrap_or_default();
    // SAFETY: allocated by ConvertSidToStringSidW, freed once.
    unsafe { LocalFree(Some(HLOCAL(out.0.cast()))) };
    if kind != SidTypeUser || !sid_text.starts_with("S-1-5-21-") {
        bail!(
            "{name} is not a person's account (it is a group or one of Windows' own): the \
             service is installed for the account whose computer this is"
        );
    }
    Ok(sid_text)
}

/// The profile folder of the account with SID `sid`, as Windows' own
/// record of it says (`ProfileList`, which only administrators can
/// change).
pub fn profile_of(sid: &str) -> anyhow::Result<PathBuf> {
    let key: Vec<u16> =
        format!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList\\{sid}")
            .encode_utf16()
            .chain([0])
            .collect();
    let mut buffer = vec![0u16; 1024];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: a NUL-terminated key, a static value name, and a buffer whose
    // size in bytes is passed. A REG_EXPAND_SZ value comes back expanded.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            w!("ProfileImagePath"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if rc.is_err() {
        bail!(
            "Windows has no profile folder for this account yet: sign in to it once, then try \
             again"
        );
    }
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..end]));
    anyhow::ensure!(
        path.is_absolute(),
        "Windows' record of this account's profile folder is not a full path"
    );
    Ok(path)
}
