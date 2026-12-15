//! The device key file on Windows: created with an access list that lets
//! only the current user in, and checked for anyone else who can read it.
//!
//! This stands in for the Windows credential store or the TPM, which are
//! planned. A file inherits its folder's access list unless told otherwise,
//! and under `AppData` that list also admits SYSTEM and the
//! Administrators group, so the key is created with a protected list of
//! one entry instead.

use std::{
    fs::File,
    io::{self, Write},
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, RawHandle},
    },
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, GENERIC_WRITE, HANDLE, HLOCAL, LocalFree},
        Security::{
            ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                ConvertStringSidToSidW, GetNamedSecurityInfoW, GetSecurityInfo, SDDL_REVISION_1,
                SE_FILE_OBJECT, SE_KERNEL_OBJECT,
            },
            DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetAclInformation,
            GetSecurityDescriptorControl, GetTokenInformation, LookupAccountSidW,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf,
            SECURITY_ATTRIBUTES, SID_NAME_USE, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
            TokenElevation, TokenUser,
        },
        Storage::FileSystem::{CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_NONE},
        System::{
            Pipes::ImpersonateNamedPipeClient,
            Threading::{
                GetCurrentProcess, GetCurrentThread, OpenProcess, OpenProcessToken,
                OpenThreadToken, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

/// `ACCESS_ALLOWED_ACE_TYPE`.
const ACCESS_ALLOWED: u8 = 0;
/// Access bits that let someone read the file: `FILE_READ_DATA`,
/// `GENERIC_ALL` and `GENERIC_READ`.
const READ_BITS: u32 = 0x1 | 0x1000_0000 | 0x8000_0000;

/// The current user's SID, kept in the buffer `GetTokenInformation` filled.
struct UserSid {
    buf: Vec<u64>,
}

impl UserSid {
    fn current() -> io::Result<Self> {
        // SAFETY: this process's pseudo-handle, which needs no closing.
        Self::of(unsafe { GetCurrentProcess() })
    }

    /// The user `process` runs as.
    fn of(process: HANDLE) -> io::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: a live process handle and an out-pointer to a local;
        // the token is closed by `of_token`.
        unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }?;
        Self::of_token(token)
    }

    /// The user `token` is for. Closes the token.
    fn of_token(token: HANDLE) -> io::Result<Self> {
        let mut len = 0;
        // SAFETY: a size query with no buffer; it fails, filling `len`.
        let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut len) };
        // u64s, so the TOKEN_USER at its start is aligned.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: the buffer holds `len` bytes, as asked for above.
        let read = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr().cast()),
                len,
                &mut len,
            )
        };
        // SAFETY: the token opened above, closed once.
        let _ = unsafe { CloseHandle(token) };
        read?;
        Ok(Self { buf })
    }

    fn psid(&self) -> PSID {
        // SAFETY: the buffer starts with the TOKEN_USER Windows wrote, and
        // its SID points into the same buffer, which `self` keeps alive.
        unsafe { (*(self.buf.as_ptr() as *const TOKEN_USER)).User.Sid }
    }

    fn to_string(&self) -> io::Result<String> {
        let mut text = PWSTR::null();
        // SAFETY: a valid SID and an out-pointer; the string is freed below.
        unsafe { ConvertSidToStringSidW(self.psid(), &mut text) }?;
        // SAFETY: Windows returned a NUL-terminated string.
        let s = unsafe { text.to_string() };
        // SAFETY: allocated by ConvertSidToStringSidW, freed once.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        s.map_err(|_| io::Error::other("the user's SID isn't text"))
    }
}

/// The account a named pipe's client runs as, from the identity it
/// connected with: this works for a caller of another integrity level
/// (an elevated `ssh`), whose process an unelevated server may not open.
/// Windows allows it only after a read from the pipe. The calling thread
/// holds the caller's identity between two calls here and nothing else
/// runs on it; if it cannot go back, the process ends rather than go on as
/// someone else.
pub fn pipe_client_sid(pipe: RawHandle) -> io::Result<String> {
    let pipe = HANDLE(pipe);
    // SAFETY: a live pipe handle the caller owns.
    unsafe { ImpersonateNamedPipeClient(pipe) }?;
    let mut token = HANDLE::default();
    // SAFETY: this thread's pseudo-handle and an out-pointer to a local.
    // Checked as this process, so a caller's own limits do not apply.
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) };
    // SAFETY: no arguments; ends the impersonation begun above.
    if unsafe { RevertToSelf() }.is_err() {
        std::process::abort();
    }
    opened?;
    UserSid::of_token(token)?.to_string()
}

/// The owner of a kernel object (a named pipe this program opened), as
/// `S-1-...` text. Only that account, or an administrator, can have made
/// an object with this owner.
pub fn object_owner_sid(object: RawHandle) -> io::Result<String> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a live handle and out-pointers to locals. The owner points
    // into the descriptor, which is freed below.
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(object),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status.0 as i32));
    }
    let mut text = PWSTR::null();
    // SAFETY: the owner SID Windows returned, alive in the descriptor.
    let converted = unsafe { ConvertSidToStringSidW(owner, &mut text) };
    let sid = converted.map_err(io::Error::from).and_then(|()| {
        // SAFETY: Windows returned a NUL-terminated string.
        let s = unsafe { text.to_string() };
        // SAFETY: allocated by ConvertSidToStringSidW, freed once.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        s.map_err(|_| io::Error::other("the owner's SID isn't text"))
    });
    // SAFETY: allocated by GetSecurityInfo, freed once.
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    sid
}

/// The account this program runs as, as `S-1-...` text.
pub fn current_user_sid() -> io::Result<String> {
    UserSid::current()?.to_string()
}

/// Whether this process runs with an administrator's rights, elevated.
/// Anything that cannot be asked counts as elevated: the caller then
/// leaves folders another account can change alone.
pub fn elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: this process's pseudo-handle and an out-pointer to a local;
    // the token is closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return true;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0u32;
    // SAFETY: a live token, and a buffer of the size this class fills.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    // SAFETY: the token opened above, closed once.
    let _ = unsafe { CloseHandle(token) };
    read.is_err() || elevation.TokenIsElevated != 0
}

/// The account the process `pid` runs as, as `S-1-...` text: who is at
/// the other end of a named pipe, once Windows has said which process is.
pub fn process_user_sid(pid: u32) -> io::Result<String> {
    // SAFETY: opens a handle that is closed below; a process that is gone
    // or may not be asked about fails here.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }?;
    let sid = UserSid::of(process).and_then(|sid| sid.to_string());
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { CloseHandle(process) };
    sid
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// The machine-wide folder `path` is in, when it is in it: the folder of
/// a host installed as a service (`crate::machine`). Its own access list
/// (the system account, administrators and the install's owner, set by
/// the installer and inherited by everything in it) is what "private"
/// means there: the service and its owner's programs both write its
/// files, and a list naming only whichever wrote one last would lock the
/// other out.
fn machine_folder(path: &Path) -> Option<std::path::PathBuf> {
    crate::machine::path().filter(|folder| path.starts_with(folder))
}

/// Creates `path`, which must not exist, readable and writable by the
/// current user only, and writes `bytes` to it. In the machine-wide
/// folder, by those that folder admits (`machine_folder`).
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if machine_folder(path).is_some() {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)?;
        return file.write_all(bytes);
    }
    let user = UserSid::current()?;
    // A protected list (P: nothing inherited) with one entry: full access
    // (FA) for the user.
    let sddl: Vec<u16> = format!("D:P(A;;FA;;;{})", user.to_string()?)
        .encode_utf16()
        .chain([0])
        .collect();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated string and an out-pointer; the descriptor
    // is freed below.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let name = wide(path);
    // SAFETY: a NUL-terminated path, and attributes whose descriptor lives
    // until after the call.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_NONE,
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    // SAFETY: allocated by the conversion above, freed once.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    // The error as Windows' own code, not the HRESULT the `windows` crate
    // carries: only then does `ErrorKind::AlreadyExists` match a key another
    // program wrote first (`Identity::load_or_create` waits for that one).
    let handle = handle.map_err(|e| match e.code().0 as u32 {
        hr if hr & 0xFFFF_0000 == 0x8007_0000 => io::Error::from_raw_os_error((hr & 0xFFFF) as i32),
        _ => io::Error::from(e),
    })?;
    // SAFETY: a handle just opened and owned by nobody else; the File
    // takes it over and closes it.
    let mut file = unsafe { File::from_raw_handle(handle.0) };
    file.write_all(bytes)
}

/// Who besides the current user may read the file at `path`, by account
/// name. Empty when only the user can. In the machine-wide folder, who
/// besides those the folder itself admits.
pub fn key_file_readers(path: &Path) -> io::Result<Vec<String>> {
    let readers = readers_of(path)?;
    match machine_folder(path) {
        Some(folder) => {
            let expected = readers_of(&folder)?;
            Ok(readers
                .into_iter()
                .filter(|reader| !expected.contains(reader))
                .collect())
        }
        None => Ok(readers),
    }
}

fn readers_of(path: &Path) -> io::Result<Vec<String>> {
    let user = UserSid::current()?;
    let name = wide(path);
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated path and out-pointers; the descriptor, which
    // holds the list, is freed below.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc.0 as i32));
    }
    let readers = readers_in(dacl, &user);
    // SAFETY: allocated by GetNamedSecurityInfoW, freed once, after the
    // last use of `dacl`, which points into it.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    readers
}

fn readers_in(dacl: *mut ACL, user: &UserSid) -> io::Result<Vec<String>> {
    if dacl.is_null() {
        // No list at all lets everyone in.
        return Ok(vec!["everyone (the file has no access list)".to_owned()]);
    }
    let mut size = ACL_SIZE_INFORMATION::default();
    // SAFETY: a live list and a buffer of the size passed.
    unsafe {
        GetAclInformation(
            dacl,
            (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }?;
    let mut others = vec![];
    for i in 0..size.AceCount {
        let mut ace = std::ptr::null_mut();
        // SAFETY: an index below the list's count; the entry points into
        // the list, which lives until the caller frees it.
        unsafe { GetAce(dacl, i, &mut ace) }?;
        // SAFETY: every entry starts with an ACE_HEADER.
        let header = unsafe { *(ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_ALLOWED {
            continue;
        }
        // SAFETY: an access-allowed entry is an ACCESS_ALLOWED_ACE, whose
        // SID starts at `SidStart` and runs on inside the entry.
        let (mask, sid) = unsafe {
            let allowed = ace as *const ACCESS_ALLOWED_ACE;
            (
                (*allowed).Mask,
                PSID(std::ptr::addr_of!((*allowed).SidStart) as *mut _),
            )
        };
        // SAFETY: both SIDs are valid for the duration of the call.
        if mask & READ_BITS == 0 || unsafe { EqualSid(sid, user.psid()) }.is_ok() {
            continue;
        }
        others.push(account_name(sid));
    }
    Ok(others)
}

/// `DOMAIN\name` for a SID, or the SID itself when it has no name.
fn account_name(sid: PSID) -> String {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut name_len, mut domain_len) = (name.len() as u32, domain.len() as u32);
    let mut kind = SID_NAME_USE::default();
    // SAFETY: buffers with their lengths in characters, and a valid SID.
    let found = unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            sid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )
    };
    if found.is_ok() {
        let name = String::from_utf16_lossy(&name[..name_len as usize]);
        let domain = String::from_utf16_lossy(&domain[..domain_len as usize]);
        return if domain.is_empty() {
            name
        } else {
            format!("{domain}\\{name}")
        };
    }
    let mut text = PWSTR::null();
    // SAFETY: a valid SID and an out-pointer; the string is freed below.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) }.is_ok() {
        // SAFETY: Windows returned a NUL-terminated string.
        let s = unsafe { text.to_string() }.unwrap_or_default();
        // SAFETY: allocated by ConvertSidToStringSidW, freed once.
        unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
        return s;
    }
    "an unknown account".to_owned()
}

/// Makes the folder `path`, which must not exist, with the owner and
/// access list `sddl` from the start: there is no moment in which it has
/// the list of the folder around it, and nothing is inherited into it.
pub(crate) fn make_dir(path: &Path, sddl: &str) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::CreateDirectoryW;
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
    }?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let name = wide(path);
    // SAFETY: a NUL-terminated path, and attributes whose descriptor lives
    // until after the call.
    let made = unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) };
    // SAFETY: allocated by the conversion above, freed once.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    Ok(made?)
}

/// A SID as `S-1-...` text.
fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = PWSTR::null();
    // SAFETY: a valid SID and an out-pointer; the string is freed below.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }?;
    // SAFETY: Windows returned a NUL-terminated string.
    let s = unsafe { text.to_string() };
    // SAFETY: allocated by ConvertSidToStringSidW, freed once.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    s.map_err(|_| io::Error::other("a SID isn't text"))
}

/// `DOMAIN\name` for a SID given as `S-1-...` text, or the text itself
/// when Windows has no name for it.
pub fn account_name_of(sid: &str) -> String {
    let text: Vec<u16> = sid.encode_utf16().chain([0]).collect();
    let mut psid = PSID::default();
    // SAFETY: a NUL-terminated string and an out-pointer; the SID is freed
    // below.
    if unsafe { ConvertStringSidToSidW(PCWSTR(text.as_ptr()), &mut psid) }.is_err() {
        return sid.to_owned();
    }
    let name = account_name(psid);
    // SAFETY: allocated by ConvertStringSidToSidW, freed once.
    unsafe { LocalFree(Some(HLOCAL(psid.0))) };
    name
}

/// What decides whether the folder at `path` is the machine-wide folder an
/// install made (`crate::machine::judge`): whether it is a link, its owner,
/// whether its access list is protected from its parent's, and the list.
pub(crate) fn folder_facts(path: &Path) -> io::Result<crate::machine::Facts> {
    use std::os::windows::fs::MetadataExt;
    /// `FILE_ATTRIBUTE_REPARSE_POINT`: a junction or a symbolic link.
    const REPARSE: u32 = 0x400;
    /// `SE_DACL_PROTECTED`.
    const PROTECTED: u16 = 0x1000;
    let link = std::fs::symlink_metadata(path)?.file_attributes() & REPARSE != 0;
    let name = wide(path);
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated path and out-pointers; the descriptor, which
    // holds the owner and the list, is freed below.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(name.as_ptr()),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            &mut sd,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(rc.0 as i32));
    }
    let facts = (|| {
        let (mut control, mut revision) = (0u16, 0u32);
        // SAFETY: the descriptor read above, and out-pointers to locals.
        unsafe { GetSecurityDescriptorControl(sd, &mut control, &mut revision) }?;
        Ok(crate::machine::Facts {
            link,
            owner: sid_text(owner)?,
            protected: control & PROTECTED != 0,
            entries: entries_of(dacl)?,
        })
    })();
    // SAFETY: allocated by GetNamedSecurityInfoW, freed once, after the
    // last use of `owner` and `dacl`, which point into it.
    unsafe { LocalFree(Some(HLOCAL(sd.0))) };
    facts
}

/// Every entry of an access list, as `crate::machine::judge` reads them.
fn entries_of(dacl: *mut ACL) -> io::Result<Vec<crate::machine::Entry>> {
    use crate::machine::Entry;
    if dacl.is_null() {
        // No list at all lets everyone in.
        return Ok(vec![Entry {
            sid: "S-1-1-0".to_owned(),
            allow: true,
            mask: 0x1f_01ff,
            flags: 0,
        }]);
    }
    let mut size = ACL_SIZE_INFORMATION::default();
    // SAFETY: a live list and a buffer of the size passed.
    unsafe {
        GetAclInformation(
            dacl,
            (&mut size as *mut ACL_SIZE_INFORMATION).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }?;
    let mut entries = Vec::new();
    for i in 0..size.AceCount {
        let mut ace = std::ptr::null_mut();
        // SAFETY: an index below the list's count; the entry points into
        // the list, which lives until the caller frees it.
        unsafe { GetAce(dacl, i, &mut ace) }?;
        // SAFETY: every entry starts with an ACE_HEADER.
        let header = unsafe { *(ace as *const ACE_HEADER) };
        // Allow (0) and deny (1) entries share a layout: the header, the
        // mask, then the SID. Any other kind is reported as not an allow.
        let (mask, sid) = if header.AceType <= 1 {
            // SAFETY: as in `readers_in`: the SID starts at `SidStart`.
            unsafe {
                let allowed = ace as *const ACCESS_ALLOWED_ACE;
                (
                    (*allowed).Mask,
                    sid_text(PSID(std::ptr::addr_of!((*allowed).SidStart) as *mut _))?,
                )
            }
        } else {
            (0, format!("an entry of type {}", header.AceType))
        };
        entries.push(Entry {
            sid,
            allow: header.AceType == ACCESS_ALLOWED,
            mask,
            flags: header.AceFlags,
        });
    }
    Ok(entries)
}
