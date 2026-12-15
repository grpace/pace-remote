//! What the shell holder needs of each system ([`crate::hold`]): the
//! channel a host reaches it on and the check of who is at its other end,
//! starting it where it outlives the host, and what a shell is running.

use crate::hold::{Account, Io, may_reach, own_account};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
};

/// The command that starts a holder: the host's own program, as it still
/// works after this run has ended (inside an AppImage, the AppImage).
#[derive(Debug, Clone)]
pub struct Launch {
    /// The program to run.
    pub program: PathBuf,
    /// What goes before `shells --at PLACE`.
    pub args: Vec<OsString>,
}

/// How a holder was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Started {
    /// As a unit of its own in the user's service manager.
    #[cfg(target_os = "linux")]
    Unit,
    /// As a scheduled task of its own (Windows), started on demand.
    #[cfg(windows)]
    Task,
    /// As a process in a session of its own.
    Detached,
}

fn refused(place: &Path, why: impl std::fmt::Display) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "what answers at {} isn't this account's shell holder: {why}",
            place.display()
        ),
    )
}

// ---------------------------------------------------------------------
// Unix: a socket in a folder of the account's own.

#[cfg(unix)]
pub(crate) struct Listener {
    listener: tokio::net::UnixListener,
    place: PathBuf,
    /// The socket file this listener made, so only that one is removed.
    made: Option<(u64, u64)>,
}

#[cfg(unix)]
fn peer_of(stream: &tokio::net::UnixStream) -> Option<Account> {
    stream.peer_cred().ok().map(|cred| Account::Uid(cred.uid()))
}

#[cfg(unix)]
impl Listener {
    pub(crate) async fn bind(place: &Path) -> io::Result<Self> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if let Some(dir) = place.parent() {
            crate::hold::private_dir(dir)?;
        }
        if tokio::net::UnixStream::connect(place).await.is_ok() {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("a shell holder already answers at {}", place.display()),
            ));
        }
        // Nobody answers there: what is left is a dead holder's.
        let _ = std::fs::remove_file(place);
        let listener = tokio::net::UnixListener::bind(place)?;
        let made = std::fs::symlink_metadata(place)
            .ok()
            .map(|m| (m.dev(), m.ino()));
        std::fs::set_permissions(place, std::fs::Permissions::from_mode(0o600))?;
        Ok(Self {
            listener,
            place: place.to_owned(),
            made,
        })
    }

    /// The next caller that is this account's own. Anyone else is hung up
    /// on before a byte is read.
    pub(crate) async fn accept(&mut self) -> io::Result<Box<dyn Io>> {
        let own = own_account()?;
        loop {
            let (stream, _) = self.listener.accept().await?;
            match may_reach(&own, peer_of(&stream).as_ref()) {
                Ok(()) => return Ok(Box::new(stream)),
                Err(why) => tracing::warn!("refused a caller of the shell holder: {why}"),
            }
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        use std::os::unix::fs::MetadataExt;
        let now = std::fs::symlink_metadata(&self.place)
            .ok()
            .map(|m| (m.dev(), m.ino()));
        if now.is_some() && now == self.made {
            let _ = std::fs::remove_file(&self.place);
        }
    }
}

/// Connects to the holder at `place`, if one answers there, and checks
/// that it is this account's own before a byte is sent.
#[cfg(unix)]
pub(crate) async fn connect(place: &Path) -> io::Result<Option<Box<dyn Io>>> {
    let stream = match tokio::net::UnixStream::connect(place).await {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    may_reach(&own_account()?, peer_of(&stream).as_ref()).map_err(|why| refused(place, why))?;
    Ok(Some(Box::new(stream)))
}

/// Starts the holder outside whatever started this program, so it goes on
/// when this program and its service end.
#[cfg(unix)]
pub(crate) fn launch(launch: &Launch, place: &Path) -> io::Result<Started> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    let mut args = launch.args.clone();
    args.extend(["shells".into(), "--at".into(), place.into()]);

    // Linux: a unit of its own in the user's service manager, beside the
    // host's rather than inside it. A service manager stops a service by
    // ending every process in it, however it was started, so a process
    // the host merely let go of would end with the host.
    #[cfg(target_os = "linux")]
    if let Some(unit) = unit_name(place)
        && dirs::runtime_dir().is_some_and(|dir| dir.join("systemd/private").exists())
    {
        let out = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "--unit", &unit])
            .args([
                "--description",
                "Pace Remote: this computer's kept shells",
                // Asked to stop, the holder ends its shells itself; what
                // is left is then stopped for it.
                "--property=KillMode=mixed",
                "--property=TimeoutStopSec=10",
            ])
            .arg("--")
            .arg(&launch.program)
            .args(&args)
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(out) if out.status.success() => return Ok(Started::Unit),
            Ok(out) => {
                let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
                // One is starting already: wait for that one.
                if said.contains("already") {
                    return Ok(Started::Unit);
                }
                tracing::warn!(
                    "the user's service manager would not start the shell holder ({said}): \
                     starting it as a plain process"
                );
            }
            Err(e) => tracing::debug!("no systemd-run here ({e}): a plain process holds shells"),
        }
    }

    let mut cmd = Command::new(&launch.program);
    cmd.args(&args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and touches only the child. A
    // session of its own: no terminal's hang-up and no signal to the
    // host's process group reaches it.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    // Reaped when it ends, if this program is still here to.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(Started::Detached)
}

/// The holder's unit in the user's service manager, from where it
/// listens: `pace-remote-shells-<tag>.service`.
#[cfg(target_os = "linux")]
pub fn unit_name(place: &Path) -> Option<String> {
    let stem = place.file_stem()?.to_str()?;
    Some(format!("pace-remote-{stem}.service"))
}

/// A process's command line as one line, its program named without its
/// folder (`make -j8 test`).
#[cfg(unix)]
pub(crate) fn command_line(pid: u32) -> Option<String> {
    let args = arguments(pid)?;
    let mut words = args.iter().filter(|a| !a.is_empty());
    let program = words.next()?;
    let program = program.rsplit('/').next().unwrap_or(program);
    // A login shell is named with a dash in front.
    let mut line = program.trim_start_matches('-').to_owned();
    for word in words {
        line.push(' ');
        line.push_str(word);
    }
    let line: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut end = line.len().min(200);
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    (!line.is_empty()).then(|| {
        if end < line.len() {
            format!("{}…", &line[..end])
        } else {
            line
        }
    })
}

#[cfg(target_os = "linux")]
fn arguments(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|b| *b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    if args.iter().all(String::is_empty) {
        // A process with no command line of its own: its name.
        let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        return Some(vec![name.trim().to_owned()]);
    }
    Some(args)
}

#[cfg(target_os = "macos")]
fn arguments(pid: u32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
    let mut size: libc::size_t = 0;
    // SAFETY: a size query: no buffer, and `size` is a valid out-pointer.
    let asked = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if asked != 0 || size < 8 {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: the buffer holds `size` bytes, which the call may shorten.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 || size < 8 {
        return None;
    }
    buf.truncate(size);
    // The count of arguments, the program's path, zero bytes, then each
    // argument ended by a zero byte (and the environment, not read).
    let count = i32::from_ne_bytes(buf[..4].try_into().ok()?).max(0) as usize;
    let rest = &buf[4..];
    let path_end = rest.iter().position(|b| *b == 0)?;
    let mut at = path_end;
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let args: Vec<String> = rest[at..]
        .split(|b| *b == 0)
        .take(count)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

/// The current folder of process `pid`, as the system keeps it.
#[cfg(target_os = "macos")]
pub(crate) fn folder_of(pid: u32) -> Option<String> {
    // SAFETY: a plain struct the call fills; zero is a valid value for it.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` is writable for `size` bytes, as the call is told.
    let got = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    // SAFETY: the kernel wrote a zero-terminated path; the array is plain
    // chars of the struct just filled.
    let path =
        unsafe { std::ffi::CStr::from_ptr(std::ptr::addr_of!(info.pvi_cdir.vip_path).cast()) };
    let path = std::str::from_utf8(path.to_bytes()).ok()?;
    (!path.is_empty()).then(|| path.to_owned())
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn arguments(_pid: u32) -> Option<Vec<String>> {
    None
}

// ---------------------------------------------------------------------
// Windows: a named pipe whose access list holds one account.

#[cfg(windows)]
mod win {
    use super::*;
    use crate::own_pipe::{IDENTIFY_ONLY, instance};
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer};
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId},
        },
    };

    /// `ERROR_PIPE_BUSY`: every instance of the pipe is taken; one is
    /// made for the next caller a moment later.
    const PIPE_BUSY: i32 = 231;

    pub(crate) struct Listener {
        next: NamedPipeServer,
        place: PathBuf,
        own: String,
    }

    fn account_of(pid: u32) -> Option<Account> {
        pace_network::process_user_sid(pid).ok().map(Account::Sid)
    }

    impl Listener {
        pub(crate) async fn bind(place: &Path) -> io::Result<Self> {
            let Account::Sid(own) = own_account()? else {
                unreachable!("a Windows account is a SID")
            };
            // The first of its name: a pipe someone else made there is
            // not joined.
            let next = instance(place, &own, true)?;
            Ok(Self {
                next,
                place: place.to_owned(),
                own,
            })
        }

        pub(crate) async fn accept(&mut self) -> io::Result<Box<dyn Io>> {
            let own = Account::Sid(self.own.clone());
            loop {
                self.next.connect().await?;
                let fresh = instance(&self.place, &self.own, false)?;
                let pipe = std::mem::replace(&mut self.next, fresh);
                let mut pid = 0u32;
                // SAFETY: the pipe's own handle, live, and an out-pointer
                // to a local.
                let known =
                    unsafe { GetNamedPipeClientProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }
                        .is_ok();
                let peer = known.then(|| account_of(pid)).flatten();
                match may_reach(&own, peer.as_ref()) {
                    Ok(()) => return Ok(Box::new(pipe)),
                    Err(why) => tracing::warn!("refused a caller of the shell holder: {why}"),
                }
            }
        }
    }

    pub(crate) async fn connect(place: &Path) -> io::Result<Option<Box<dyn Io>>> {
        let mut tries = 0;
        let pipe = loop {
            match ClientOptions::new()
                .security_qos_flags(IDENTIFY_ONLY)
                .open(place)
            {
                Ok(pipe) => break pipe,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && tries < 40 => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
                Err(e) => return Err(e),
            }
        };
        let mut pid = 0u32;
        // SAFETY: the pipe's own handle, live, and an out-pointer to a
        // local.
        let known =
            unsafe { GetNamedPipeServerProcessId(HANDLE(pipe.as_raw_handle()), &mut pid) }.is_ok();
        let peer = known.then(|| account_of(pid)).flatten();
        may_reach(&own_account()?, peer.as_ref()).map_err(|why| refused(place, why))?;
        Ok(Some(Box::new(pipe)))
    }

    pub(crate) fn launch(launch: &Launch, place: &Path) -> io::Result<Started> {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        // Out of the job the service runs its helpers in, which ends
        // everything in it with the service.
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let mut args = launch.args.clone();
        args.extend(["shells".into(), "--at".into(), place.into()]);
        let mut cmd = Command::new(&launch.program);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(
                DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB,
            );
        let refused = match cmd.spawn() {
            Ok(_) => return Ok(Started::Detached),
            Err(e) => e,
        };
        // A job that lets nothing leave it: Task Scheduler's, which the
        // host started at sign-in runs in, and which ends everything in
        // it when the task is ended (an update's restart). What Task
        // Scheduler starts itself is in a job of its own, so the holder
        // becomes a task of its own, started on demand and by nothing
        // else, which removes itself when it holds no shell.
        match launch_as_task(launch, place) {
            Ok(()) => Ok(Started::Task),
            Err(task) => Err(io::Error::other(format!(
                "it may not leave the job this computer runs in ({refused}), and couldn't be \
                 started as a scheduled task of its own ({task})"
            ))),
        }
    }

    /// The scheduled task a holder runs as, when it must: named for where
    /// it listens, `pace-host-shells-<tag>`.
    pub fn task_name(place: &Path) -> Option<String> {
        let name = place.file_name()?.to_str()?;
        let tag = name.strip_prefix("pace-remote-shells-")?;
        Some(format!("{TASK_PREFIX}{tag}"))
    }

    /// What every holder's task is named with.
    pub const TASK_PREFIX: &str = "pace-host-shells-";

    fn schtasks(args: &[&str]) -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("schtasks")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ))
        }
    }

    /// Removes a holder's task, once the holder is done. Its own last act,
    /// and an uninstall's.
    pub fn remove_task(name: &str) {
        let _ = schtasks(&["/delete", "/tn", name, "/f"]);
    }

    fn launch_as_task(launch: &Launch, place: &Path) -> io::Result<()> {
        let name = task_name(place)
            .ok_or_else(|| io::Error::other("the holder's place has no name for a task"))?;
        let Account::Sid(sid) = own_account()? else {
            unreachable!("a Windows account is a SID")
        };
        let xml = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
        };
        let mut arguments = String::new();
        for arg in &launch.args {
            arguments.push_str(&format!("\"{}\" ", arg.to_string_lossy()));
        }
        arguments.push_str(&format!(
            "shells --at \"{}\" --task \"{name}\"",
            place.display()
        ));
        // No trigger: it runs when the host asks, and never by itself. No
        // time limit and no stopping on battery, which a task made the
        // plain way has, and which would end a build at an hour of
        // Windows' choosing.
        let task = format!(
            r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Pace Remote: holds this computer's kept shells, so they outlive a restart of its host. Started with the first kept shell; removes itself when none is left.</Description>
  </RegistrationInfo>
  <Triggers />
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
            sid = xml(&sid),
            command = xml(&launch.program.to_string_lossy()),
            arguments = xml(&arguments),
        );
        // schtasks reads the definition from a file, in UTF-16.
        let file = std::env::temp_dir().join(format!("{name}-{}.xml", std::process::id()));
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(task.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&file, bytes)?;
        let made = schtasks(&[
            "/create",
            "/tn",
            &name,
            "/xml",
            &file.to_string_lossy(),
            "/f",
        ]);
        let _ = std::fs::remove_file(&file);
        made?;
        schtasks(&["/run", "/tn", &name])
    }

    /// Lets go of the console window Windows opens for a program a task
    /// starts: the holder shows nothing.
    pub fn hide_console() {
        // SAFETY: detaches this process from its console, if it has one.
        let _ = unsafe { windows::Win32::System::Console::FreeConsole() };
    }

    /// The current folder of process `pid`: read from its process
    /// parameters, where Windows keeps it. Windows has no call that asks.
    pub(crate) fn folder_of(pid: u32) -> Option<String> {
        use windows::{
            Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
            Win32::System::{
                Diagnostics::Debug::ReadProcessMemory,
                Threading::{
                    OpenProcess, PROCESS_BASIC_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
                    PROCESS_VM_READ,
                },
            },
        };
        // Where a 64-bit process's parameters and its current folder are:
        // the layout of `PEB` and `RTL_USER_PROCESS_PARAMETERS`, the same
        // on x64 and ARM64 and unchanged since Vista.
        const PEB_PARAMETERS: usize = 0x20;
        const PARAMETERS_FOLDER: usize = 0x38;
        // SAFETY: the handle is closed on every path below; each read is
        // into a local buffer of the size the call is told, and a read of
        // another process's memory cannot harm this one.
        unsafe {
            let process = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                false,
                pid,
            )
            .ok()?;
            let read = |at: usize, to: *mut core::ffi::c_void, len: usize| {
                ReadProcessMemory(process, at as *const _, to, len, None).is_ok()
            };
            let folder = (|| {
                let mut basic = PROCESS_BASIC_INFORMATION::default();
                let mut len = 0u32;
                NtQueryInformationProcess(
                    process,
                    ProcessBasicInformation,
                    std::ptr::from_mut(&mut basic).cast(),
                    std::mem::size_of::<PROCESS_BASIC_INFORMATION>() as u32,
                    &mut len,
                )
                .ok()
                .ok()?;
                let mut params = 0usize;
                let peb = basic.PebBaseAddress as usize;
                read(
                    peb + PEB_PARAMETERS,
                    std::ptr::from_mut(&mut params).cast(),
                    std::mem::size_of::<usize>(),
                )
                .then_some(())?;
                // A UNICODE_STRING: its length in bytes, then its buffer.
                let mut length = 0u16;
                read(
                    params + PARAMETERS_FOLDER,
                    std::ptr::from_mut(&mut length).cast(),
                    2,
                )
                .then_some(())?;
                let mut buffer = 0usize;
                read(
                    params + PARAMETERS_FOLDER + 8,
                    std::ptr::from_mut(&mut buffer).cast(),
                    std::mem::size_of::<usize>(),
                )
                .then_some(())?;
                if length == 0 || length > 4096 || buffer == 0 {
                    return None;
                }
                let mut wide = vec![0u16; usize::from(length) / 2];
                read(buffer, wide.as_mut_ptr().cast(), usize::from(length)).then_some(())?;
                let path = String::from_utf16_lossy(&wide);
                // `C:\\Users\\me\\`: the trailing backslash only on a root.
                let trimmed = path.trim_end_matches('\\');
                Some(if trimmed.len() <= 2 {
                    path.clone()
                } else {
                    trimmed.to_owned()
                })
            })();
            let _ = CloseHandle(process);
            folder
        }
    }

    /// The newest process `pid` started that is still running, by its
    /// program's name (`ping.exe`): what a shell is running. The console
    /// host every shell has is not one.
    pub(crate) fn newest_child(pid: u32) -> Option<String> {
        // SAFETY: a snapshot handle, closed below; the entry is a plain
        // struct whose size is set as the calls require.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut found = None;
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more {
                if entry.th32ParentProcessID == pid {
                    let len = entry
                        .szExeFile
                        .iter()
                        .position(|c| *c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                    if !name.eq_ignore_ascii_case("conhost.exe") {
                        found = Some(name);
                    }
                }
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
            found
        }
    }
}

#[cfg(windows)]
pub(crate) use win::{Listener, connect, folder_of, launch, newest_child};
#[cfg(windows)]
pub use win::{TASK_PREFIX, hide_console, remove_task};
