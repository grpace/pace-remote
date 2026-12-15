//! The session at the computer's own screen and keyboard (the console),
//! and starting a helper in it: as SYSTEM with that session's ID, or as
//! the user signed in there. Only the service can do either; both need
//! privileges only SYSTEM holds.
//!
//! A helper gets three handles and nothing else: its standard input and
//! output, which are anonymous pipes to the service, and the log as its
//! standard error.

use super::policy::{Console, Desktop, Job, Who};
use anyhow::Context;
use std::{
    fs::File,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_NO_TOKEN, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
        },
        Security::{
            Authorization::ConvertSidToStringSidW, DuplicateTokenEx, GetTokenInformation,
            SECURITY_ATTRIBUTES, SecurityImpersonation, SetTokenInformation, TOKEN_ALL_ACCESS,
            TOKEN_USER, TokenPrimary, TokenSessionId, TokenUser,
        },
        System::{
            Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JobObjectExtendedLimitInformation, SetInformationJobObject,
            },
            Pipes::CreatePipe,
            RemoteDesktop::{
                WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW, WTSActive, WTSDisconnected,
                WTSEnumerateSessionsW, WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEXW,
                WTSQuerySessionInformationW, WTSQueryUserToken, WTSSessionInfoEx, WTSUserName,
            },
            Threading::{
                CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
                InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
                STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

/// The session whose screen is the computer's own, or `None` in the
/// moment between one console session ending and the next starting.
pub fn active_session() -> Option<u32> {
    // SAFETY: no arguments.
    match unsafe { WTSGetActiveConsoleSessionId() } {
        u32::MAX => None,
        id => Some(id),
    }
}

/// One string Windows keeps about a session.
fn session_text(
    session: u32,
    class: windows::Win32::System::RemoteDesktop::WTS_INFO_CLASS,
) -> Option<String> {
    let mut buffer = PWSTR::null();
    let mut bytes = 0u32;
    // SAFETY: both out-pointers are locals; the buffer Windows allocates
    // is read as the NUL-terminated string it documents, then freed once.
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session,
            class,
            &mut buffer,
            &mut bytes,
        )
        .ok()?;
        let text = buffer.to_string().ok();
        WTSFreeMemory(buffer.0.cast());
        text
    }
}

/// The account signed in at the console, if any.
pub fn signed_in_user() -> Option<String> {
    session_text(active_session()?, WTSUserName).filter(|name| !name.is_empty())
}

/// Whether the console session is locked, when Windows says.
pub fn locked() -> Option<bool> {
    let session = active_session()?;
    let mut buffer = PWSTR::null();
    let mut bytes = 0u32;
    // SAFETY: as in `session_text`; the buffer is read as the structure
    // this information class documents only when it is large enough.
    unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        )
        .ok()?;
        let flags = (bytes as usize >= size_of::<WTSINFOEXW>()).then(|| {
            let info = &*buffer.0.cast::<WTSINFOEXW>();
            info.Data.WTSInfoExLevel1.SessionFlags
        });
        WTSFreeMemory(buffer.0.cast());
        // WTS_SESSIONSTATE_LOCK is 0 and WTS_SESSIONSTATE_UNLOCK is 1.
        match flags? {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }
}

/// The desktop a helper last saw with the keyboard, and when.
static SEEN: Mutex<Option<(Desktop, Instant)>> = Mutex::new(None);

/// How long a helper's word on the desktop is believed.
const FRESH: Duration = Duration::from_secs(2);

/// Notes what a helper said about the desktop in its last answer.
pub fn note_desktop(desktop: Option<Desktop>) {
    // Guests get nothing from this moment, not from the pointer
    // watcher's next look.
    if desktop == Some(Desktop::Secure) {
        crate::picture::gate::close();
    }
    if let Some(desktop) = desktop {
        *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((desktop, Instant::now()));
    }
}

/// What the computer's screen is showing now, as the rules read it.
pub fn console() -> Console {
    if active_session().is_none() {
        return Console::Unknown;
    }
    let seen = SEEN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .filter(|(_, at)| at.elapsed() < FRESH)
        .map(|(desktop, _)| desktop);
    Console::of(signed_in_user().is_some(), locked(), seen)
}

/// Why a helper could not be started.
#[derive(Debug)]
pub enum SpawnError {
    /// Windows is between one console session and the next.
    NoConsole,
    NobodySignedIn,
    Other(anyhow::Error),
}

impl std::fmt::Display for SpawnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoConsole => f.write_str(
                "Windows has no session at the console just now (it is between one and the next)",
            ),
            Self::NobodySignedIn => f.write_str("nobody is signed in to this computer"),
            Self::Other(e) => write!(f, "{e:#}"),
        }
    }
}

impl std::error::Error for SpawnError {}

impl From<anyhow::Error> for SpawnError {
    fn from(e: anyhow::Error) -> Self {
        Self::Other(e)
    }
}

/// A running helper: the pipe to it, the pipe from it, and the session it
/// is in. Dropping it ends the helper.
pub struct Child {
    pub to: File,
    pub from: File,
    process: OwnedHandle,
    pub session: u32,
}

impl Drop for Child {
    fn drop(&mut self) {
        // SAFETY: the process handle is owned by this value. A helper that
        // already exited makes this fail, harmlessly.
        let _ = unsafe { TerminateProcess(HANDLE(self.process.as_raw_handle()), 0) };
    }
}

/// Closes a raw handle when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: the handle is this value's, closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// SYSTEM's token with `session` as its session: the service's own,
/// duplicated.
fn system_token(session: u32) -> anyhow::Result<Owned> {
    let mut own = HANDLE::default();
    // SAFETY: this process's pseudo-handle; the token is closed by `Owned`.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut own) }
        .context("cannot open the service's own token")?;
    let own = Owned(own);
    let mut token = HANDLE::default();
    // SAFETY: a live token, and an out-pointer to a local.
    unsafe {
        DuplicateTokenEx(
            own.0,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &mut token,
        )
    }
    .context("cannot duplicate the service's token")?;
    let token = Owned(token);
    // SAFETY: the value is a u32, as this information class takes, and
    // its size is passed.
    unsafe {
        SetTokenInformation(
            token.0,
            TokenSessionId,
            (&raw const session).cast(),
            size_of::<u32>() as u32,
        )
    }
    .context(
        "cannot move a token to the console session (this needs the system account: is this \
         the service?)",
    )?;
    Ok(token)
}

/// The token of the user signed in to `session`, unelevated.
fn user_token(session: u32) -> Result<Owned, SpawnError> {
    let mut token = HANDLE::default();
    // SAFETY: an out-pointer to a local.
    match unsafe { WTSQueryUserToken(session, &mut token) } {
        Ok(()) => Ok(Owned(token)),
        Err(e) if e.code() == ERROR_NO_TOKEN.to_hresult() => Err(SpawnError::NobodySignedIn),
        Err(e) => Err(SpawnError::Other(anyhow::Error::from(e).context(
            "Windows would not give the signed-in user's token (this needs the system \
             account: is this the service?)",
        ))),
    }
}

/// The SID of the account a token is for, as `S-1-...` text.
fn token_sid(token: HANDLE) -> anyhow::Result<String> {
    let mut len = 0u32;
    // SAFETY: a size query with no buffer; it fails, filling `len`.
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut len) };
    // u64s, so the TOKEN_USER at its start is aligned.
    let mut buffer = vec![0u64; (len as usize).div_ceil(8).max(1)];
    // SAFETY: a buffer of the size asked for above.
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            len,
            &mut len,
        )
    }
    .context("cannot read whose token this is")?;
    // SAFETY: the buffer starts with the TOKEN_USER Windows wrote, whose
    // SID points into the same buffer.
    let sid = unsafe { (*(buffer.as_ptr() as *const TOKEN_USER)).User.Sid };
    let mut text = PWSTR::null();
    // SAFETY: a valid SID and an out-pointer; the text is freed below.
    unsafe { ConvertSidToStringSidW(sid, &mut text) }?;
    // SAFETY: Windows returned a NUL-terminated string.
    let out = unsafe { text.to_string() };
    // SAFETY: allocated by ConvertSidToStringSidW, freed once.
    unsafe {
        windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(
            text.0.cast(),
        )))
    };
    out.context("a SID is not text")
}

/// Who is signed in at the console, by SID: `None` while nobody is.
pub fn console_user_sid() -> Result<Option<String>, SpawnError> {
    let session = active_session().ok_or(SpawnError::NoConsole)?;
    match user_token(session) {
        Ok(token) => Ok(Some(token_sid(token.0)?)),
        Err(SpawnError::NobodySignedIn) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The session the account `owner` (a SID) is signed in to: the console's
/// when it is there, else any other it holds, connected or not (a fast
/// user switch leaves it signed in behind another account). `None` while
/// it is signed in nowhere.
pub fn owner_session(owner: &str) -> Result<Option<u32>, SpawnError> {
    let is_owners = |session: u32| match user_token(session) {
        Ok(token) => token_sid(token.0).map(|sid| sid == owner).unwrap_or(false),
        Err(_) => false,
    };
    if let Some(session) = active_session()
        && is_owners(session)
    {
        return Ok(Some(session));
    }
    let mut sessions: *mut WTS_SESSION_INFOW = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: out-pointers to locals; the list is read within the count
    // Windows gave, and freed once below.
    unsafe {
        WTSEnumerateSessionsW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &mut sessions,
            &mut count,
        )
    }
    .context("cannot list this computer's sessions")?;
    // SAFETY: Windows returned `count` entries at `sessions`.
    let found = unsafe { std::slice::from_raw_parts(sessions, count as usize) }
        .iter()
        .filter(|s| s.State == WTSActive || s.State == WTSDisconnected)
        .map(|s| s.SessionId)
        .find(|session| is_owners(*session));
    // SAFETY: allocated by WTSEnumerateSessionsW, freed once.
    unsafe { WTSFreeMemory(sessions.cast()) };
    Ok(found)
}

/// An anonymous pipe: (read end, write end), both inheritable.
fn pipe() -> anyhow::Result<(Owned, Owned)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        bInheritHandle: true.into(),
        ..Default::default()
    };
    let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
    // SAFETY: out-pointers to locals, and attributes that outlive the call.
    unsafe { CreatePipe(&mut read, &mut write, Some(&attributes), 1 << 16) }
        .context("cannot create a pipe")?;
    Ok((Owned(read), Owned(write)))
}

fn keep(handle: &Owned) -> anyhow::Result<()> {
    // SAFETY: a live handle of this process.
    unsafe { SetHandleInformation(handle.0, HANDLE_FLAG_INHERIT.0, Default::default()) }
        .context("cannot keep a pipe end out of the helper")
}

/// Quotes one argument for a Windows command line, as programs split
/// one (`CommandLineToArgvW`): backslashes before a quote, or before the
/// closing quote of a path ending in one, are doubled.
pub(crate) fn quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
                continue;
            }
            _ => {}
        }
        if c != '\\' {
            out.push_str(&"\\".repeat(slashes));
            slashes = 0;
            out.push(c);
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// Every helper ends when the service does, however it ends.
fn adopt(process: HANDLE) {
    static JOB: std::sync::OnceLock<Option<isize>> = std::sync::OnceLock::new();
    let job = JOB.get_or_init(|| {
        // SAFETY: the job handle is kept for the life of the process on
        // purpose: closing it is what ends the helpers. The limit
        // structure is a local whose size is passed.
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // Breakaway: a shell the SSH helper starts may outlive it.
            limits.BasicLimitInformation.LimitFlags =
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .ok()?;
            Some(job.0 as isize)
        }
    });
    if let Some(job) = job {
        // SAFETY: both handles are live.
        if let Err(e) = unsafe { AssignProcessToJobObject(HANDLE(*job as *mut _), process) } {
            tracing::debug!("a helper was not tied to the service: {e}");
        }
    }
}

/// Starts `pace-host helper <job>` in the console session as `who`, with
/// pipes to it, its errors going to `log`.
pub fn spawn(who: Who, job: Job, log: Option<&Path>) -> Result<Child, SpawnError> {
    let session = active_session().ok_or(SpawnError::NoConsole)?;
    let token = match who {
        Who::System => system_token(session)?,
        Who::User => user_token(session)?,
    };
    spawn_with(token, session, who, job, log)
}

/// Starts a helper as the account `owner` (a SID), in `session`, and only
/// if that session's token is that account's: the session may have changed
/// hands since it was found.
pub fn spawn_owner(
    owner: &str,
    session: u32,
    job: Job,
    log: Option<&Path>,
) -> Result<Child, SpawnError> {
    let token = user_token(session)?;
    if token_sid(token.0)? != owner {
        return Err(SpawnError::NobodySignedIn);
    }
    spawn_with(token, session, Who::User, job, log)
}

fn spawn_with(
    token: Owned,
    session: u32,
    who: Who,
    job: Job,
    log: Option<&Path>,
) -> Result<Child, SpawnError> {
    // The service's log is the service's: a helper running as another
    // account than the install's owner gets no handle to it.
    let log = match who {
        Who::User
            if super::winservice::owner_sid()
                .is_none_or(|owner| token_sid(token.0).is_ok_and(|sid| sid != owner)) =>
        {
            None
        }
        _ => log,
    };
    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    let exe_wide: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut command: Vec<u16> = format!("{} helper {}", quote(&exe.to_string_lossy()), job.name())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut desktop: Vec<u16> = "winsta0\\default\0".encode_utf16().collect();

    // The helper's input: it reads, the service writes. Its output: the
    // other way round. The service's ends stay out of the helper.
    let (child_in, to) = pipe()?;
    let (from, child_out) = pipe()?;
    keep(&to)?;
    keep(&from)?;
    let log = match log.map(|path| {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
    }) {
        Some(Ok(file)) => {
            // SAFETY: a live handle of this process.
            unsafe {
                SetHandleInformation(
                    HANDLE(file.as_raw_handle()),
                    HANDLE_FLAG_INHERIT.0,
                    HANDLE_FLAG_INHERIT,
                )
            }
            .context("cannot give the helper the log")?;
            Some(file)
        }
        _ => None,
    };
    let mut inherited = vec![child_in.0, child_out.0];
    if let Some(log) = &log {
        inherited.push(HANDLE(log.as_raw_handle()));
    }

    // Only these handles are inherited, whatever else in the service is
    // inheritable at this moment.
    let mut size = 0usize;
    // SAFETY: the documented first call, which only reports the size.
    let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
    let mut list = vec![0u8; size];
    let attributes = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
    // SAFETY: the buffer is the size Windows asked for and outlives the
    // list, which is deleted below; `inherited` outlives the process
    // creation, as the attribute requires.
    unsafe {
        InitializeProcThreadAttributeList(Some(attributes), 1, None, &mut size)
            .context("cannot prepare the helper's handle list")?;
        UpdateProcThreadAttribute(
            attributes,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            Some(inherited.as_ptr().cast()),
            size_of_val(inherited.as_slice()),
            None,
            None,
        )
        .context("cannot set the helper's handle list")?;
    }
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.lpDesktop = PWSTR(desktop.as_mut_ptr());
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = child_in.0;
    startup.StartupInfo.hStdOutput = child_out.0;
    startup.StartupInfo.hStdError = log
        .as_ref()
        .map_or(HANDLE::default(), |f| HANDLE(f.as_raw_handle()));
    startup.lpAttributeList = attributes;

    // The user's helper gets the user's own environment (their profile
    // and folders), not the service's.
    let mut environment = std::ptr::null_mut();
    if who == Who::User {
        // SAFETY: an out-pointer to a local and a live token; the block
        // is destroyed below.
        unsafe { CreateEnvironmentBlock(&mut environment, Some(token.0), false) }
            .context("cannot build the signed-in user's environment")?;
    }
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: every pointer is to a local that outlives the call: the
    // NUL-terminated strings, the startup structure and its attribute
    // list, and the environment block (or null, to inherit).
    let created = unsafe {
        CreateProcessAsUserW(
            Some(token.0),
            PCWSTR(exe_wide.as_ptr()),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            true,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            (!environment.is_null()).then_some(environment.cast_const()),
            PCWSTR::null(),
            &startup.StartupInfo,
            &mut info,
        )
    };
    // SAFETY: the list initialized above, deleted once; the block, when
    // one was made, destroyed once.
    unsafe {
        DeleteProcThreadAttributeList(attributes);
        if !environment.is_null() {
            let _ = DestroyEnvironmentBlock(environment);
        }
    }
    created.with_context(|| format!("cannot start the {} helper", job.name()))?;
    // SAFETY: handles Windows just returned, each owned once from here.
    let process = unsafe {
        let _ = CloseHandle(info.hThread);
        adopt(info.hProcess);
        OwnedHandle::from_raw_handle(info.hProcess.0)
    };
    let take = |mut end: Owned| {
        let raw = std::mem::take(&mut end.0);
        // SAFETY: the pipe end is owned by `end`, which gives it up here.
        unsafe { File::from_raw_handle(raw.0) }
    };
    Ok(Child {
        to: take(to),
        from: take(from),
        process,
        session,
    })
}
