use super::{Health, last_problem, read_state};
use crate::windows::winservice;
use anyhow::{Context, bail};
use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::Command,
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, STILL_ACTIVE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
        Threading::{
            CREATE_NO_WINDOW, GetExitCodeProcess, OpenProcess, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
            TerminateProcess,
        },
    },
};

/// The task's name: `pace-host`, or a test service's name.
fn task() -> String {
    super::name()
}

pub type Display = ();

pub fn describe_display(_: &Display) -> String {
    String::new()
}

pub fn display_now(_: &[String]) -> Option<Display> {
    None
}

pub fn log_path(data_dir: &Path) -> PathBuf {
    pace_network::machine::service_dir(data_dir).join("host.log")
}

fn schtasks(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("schtasks")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .context("can't run schtasks")?;
    if !out.status.success() {
        bail!(
            "schtasks {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub(super) use crate::windows::console::quote;

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn account() -> anyhow::Result<String> {
    let user = std::env::var("USERNAME").context("USERNAME isn't set")?;
    Ok(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{user}"),
        _ => user,
    })
}

pub fn install(exe: &Path, args: &[String], data_dir: &Path, say: bool) -> anyhow::Result<()> {
    if winservice::installed() {
        bail!(
            "Pace Remote is installed as a service on this computer, which does everything \
             the sign-in task does and more. To go back to the task, remove the service \
             first: `pace share off`, from an administrator's prompt"
        );
    }
    if crate::windows::desktop::session_id() == Some(0) {
        bail!(
            "run this as the user whose screen is shared, in their session: the service \
             starts at that user's sign-in"
        );
    }
    let account = account()?;
    let arguments = args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
    let definition = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
<Description>Pace Remote host: shares this computer's screen with your devices. Installed by pace share on.</Description>
  </RegistrationInfo>
  <Triggers>
<LogonTrigger>
  <Enabled>true</Enabled>
  <UserId>{user}</UserId>
</LogonTrigger>
<TimeTrigger>
  <Enabled>true</Enabled>
  <StartBoundary>2000-01-01T00:00:00</StartBoundary>
  <Repetition>
    <Interval>PT1M</Interval>
    <StopAtDurationEnd>false</StopAtDurationEnd>
  </Repetition>
</TimeTrigger>
  </Triggers>
  <Principals>
<Principal id="Author">
  <UserId>{user}</UserId>
  <LogonType>InteractiveToken</LogonType>
  <RunLevel>LeastPrivilege</RunLevel>
</Principal>
  </Principals>
  <Settings>
<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
<AllowHardTerminate>true</AllowHardTerminate>
<StartWhenAvailable>true</StartWhenAvailable>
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
<RestartOnFailure>
  <Interval>PT1M</Interval>
  <Count>999</Count>
</RestartOnFailure>
  </Settings>
  <Actions Context="Author">
<Exec>
  <Command>{command}</Command>
  <Arguments>{arguments}</Arguments>
</Exec>
  </Actions>
</Task>
"#,
        user = xml(&account),
        command = xml(&exe.to_string_lossy()),
        arguments = xml(&arguments),
    );
    // The supervisor restarts the host. Task Scheduler's own restart
    // on failure does not notice a supervisor that was killed, so a
    // second trigger fires every minute instead (a sign-in trigger's
    // own repetition only begins at a sign-in): while the supervisor
    // runs it is ignored (IgnoreNew), and once it is gone the next one
    // starts it again. It only runs while the user is signed in. The task is started directly, not through
    // a hidden console host: Microsoft Defender's machine-learning
    // detection flagged that as persistence by malware
    // (Behavior:Win32/Persistence.A!ml); the supervisor lets go of the
    // console window Windows opens for it instead.
    //
    // schtasks reads the definition from a file, in UTF-16.
    std::fs::create_dir_all(data_dir)?;
    let file = data_dir.join("service-task.xml");
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(definition.encode_utf16().flat_map(u16::to_le_bytes));
    std::fs::write(&file, bytes).with_context(|| format!("can't write {}", file.display()))?;
    stop(data_dir);
    let created = schtasks(&[
        "/create",
        "/tn",
        &task(),
        "/xml",
        &file.to_string_lossy(),
        "/f",
    ]);
    let _ = std::fs::remove_file(&file);
    created?;
    schtasks(&["/run", "/tn", &task()])?;
    if !say {
        return Ok(());
    }
    println!(
        "Installed the scheduled task \"{}\" and started it.",
        task()
    );
    println!("It starts when {account} signs in, in their session, and restarts if it stops.");
    println!(
        "This is the lesser of two modes: nothing is shared before {account} signs in, and \
         the lock screen and Windows' permission prompts show as a still picture that \
         takes no input. For those, install the service instead: run `pace share on` \
         from an administrator's prompt, or turn on Keep Sharing at the Sign-In and Lock Screen in the app."
    );
    println!("Logs: {}", log_path(data_dir).display());
    println!("Check on it: pace share");
    Ok(())
}

/// Ends the task and the processes it started.
fn stop(data_dir: &Path) {
    let _ = schtasks(&["/end", "/tn", &task()]);
    if let Some(state) = read_state(data_dir) {
        for pid in [Some(state.supervisor_pid), state.host_pid]
            .into_iter()
            .flatten()
        {
            terminate_host(pid);
        }
    }
}

pub fn uninstall(data_dir: &Path) -> anyhow::Result<()> {
    if !installed_task() {
        println!("The service is not installed.");
        return Ok(());
    }
    uninstall_task(data_dir)
}

pub fn uninstall_task(data_dir: &Path) -> anyhow::Result<()> {
    stop(data_dir);
    schtasks(&["/delete", "/tn", &task(), "/f"])?;
    let _ = std::fs::remove_file(super::state_path(data_dir));
    println!("Stopped and removed the scheduled task \"{}\".", task());
    Ok(())
}

/// Removes the tasks kept shells' holders ran as, whatever is left of
/// them (`pace_ssh::hold`).
pub fn remove_holder_tasks() {
    let Ok(list) = schtasks(&["/query", "/fo", "csv", "/nh"]) else {
        return;
    };
    for line in list.lines() {
        // "\name","next run","status"
        let name = line.split(',').next().unwrap_or("").trim_matches('"');
        let name = name.trim_start_matches('\\');
        if name.starts_with(pace_ssh::SHELL_HOLDER_TASKS) {
            let _ = schtasks(&["/end", "/tn", name]);
            pace_ssh::remove_shell_holder_task(name);
        }
    }
}

/// Whether the sign-in task (the lesser mode) is installed.
pub fn installed_task() -> bool {
    schtasks(&["/query", "/tn", &task()]).is_ok()
}

/// Whether the host starts by itself, as the service or the task.
pub fn installed() -> bool {
    winservice::installed() || installed_task()
}

pub fn restart(data_dir: &Path) -> anyhow::Result<bool> {
    if winservice::installed() {
        winservice::restart()?;
        return Ok(true);
    }
    if !installed_task() {
        return Ok(false);
    }
    stop(data_dir);
    schtasks(&["/run", "/tn", &task()])?;
    Ok(true)
}

/// The program the sign-in task runs, when there is such a task.
pub fn task_program() -> Option<PathBuf> {
    let xml = schtasks(&["/query", "/tn", &task(), "/xml"]).ok()?;
    let start = xml.find("<Command>")? + "<Command>".len();
    let end = start + xml[start..].find("</Command>")?;
    Some(PathBuf::from(unxml(&xml[start..end])))
}

/// Every word of the sign-in task's command, the program first. `None`
/// beside the Windows service, which runs from its own copy in Program
/// Files.
pub fn installed_words() -> Option<Vec<String>> {
    if winservice::installed() {
        return None;
    }
    let xml = schtasks(&["/query", "/tn", &task(), "/xml"]).ok()?;
    let program = task_program()?;
    let arguments = xml
        .find("<Arguments>")
        .and_then(|start| {
            let start = start + "<Arguments>".len();
            let end = start + xml[start..].find("</Arguments>")?;
            Some(unxml(&xml[start..end]))
        })
        .unwrap_or_default();
    let mut words = vec![program.to_string_lossy().into_owned()];
    words.extend(split(&arguments));
    Some(words)
}

fn unxml(text: &str) -> String {
    text.replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The words of a command line as Windows splits one
/// (`CommandLineToArgvW`), which [`quote`] writes.
fn split(line: &str) -> Vec<String> {
    let mut words = vec![];
    let mut word = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut slashes = 0usize;
    for c in line.chars() {
        match c {
            '\\' => {
                slashes += 1;
                in_word = true;
                continue;
            }
            '"' => {
                word.push_str(&"\\".repeat(slashes / 2));
                if slashes % 2 == 1 {
                    word.push('"');
                } else {
                    quoted = !quoted;
                }
                slashes = 0;
                in_word = true;
                continue;
            }
            _ => {}
        }
        word.push_str(&"\\".repeat(slashes));
        slashes = 0;
        if (c == ' ' || c == '\t') && !quoted {
            if in_word {
                words.push(std::mem::take(&mut word));
                in_word = false;
            }
        } else {
            word.push(c);
            in_word = true;
        }
    }
    word.push_str(&"\\".repeat(slashes));
    if in_word {
        words.push(word);
    }
    words
}

/// Writes one line to the service's log.
pub fn note(data_dir: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut log) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(data_dir))
    {
        let _ = writeln!(log, "{line}");
    }
}

pub fn alive(pid: u32) -> bool {
    is_host(pid)
}

pub fn health(data_dir: &Path) -> Health {
    if let Some(running) = winservice::state() {
        let mut notes = vec![format!(
            "The service \"Pace Remote Host\": starts with the computer, before anyone \
             signs in, and reaches the sign-in screen, the lock screen and permission \
             prompts. Runs as the system account from {}.",
            winservice::program_dir().display()
        )];
        if !running {
            notes.push(
                "Not running. To start it, from an administrator's prompt: sc start \
                 PaceRemoteHost"
                    .to_owned(),
            );
        }
        notes.push(match crate::windows::sas::allowed() {
            true => "Send Ctrl+Alt+Del: allowed by Windows' policy.".to_owned(),
            false => "Send Ctrl+Alt+Del won't arrive: Windows' policy doesn't let a service \
                      send it. `pace doctor` says how to allow it."
                .to_owned(),
        });
        let log = log_path(data_dir);
        let text = std::fs::read(&log)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        return Health {
            installed: true,
            running,
            notes,
            logs: log.display().to_string(),
            last_error: last_problem(text.lines()),
        };
    }
    let installed = installed_task();
    let state = read_state(data_dir);
    let running = installed
        && state
            .as_ref()
            .is_some_and(|s| is_host(s.supervisor_pid) && s.host_pid.is_some_and(is_host));
    let mut notes = vec![];
    if installed {
        notes.push(
            "The sign-in task, the lesser mode: starts at your sign-in; nothing before it, \
             and no lock screen or permission prompts. For those: `pace share on` \
             from an administrator's prompt."
                .to_owned(),
        );
    }
    if installed && !running {
        notes.push(
            "Not running. It starts at sign-in; to start it now: schtasks /run /tn pace-host"
                .to_owned(),
        );
    }
    let log = log_path(data_dir);
    let text = std::fs::read(&log)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    Health {
        installed,
        running,
        notes,
        logs: log.display().to_string(),
        last_error: last_problem(text.lines()),
    }
}

/// Whether `pid` is a live pace-host process (not another program that
/// took over the number).
pub fn is_host(pid: u32) -> bool {
    // SAFETY: the handle is checked and closed; the buffers are locals
    // whose sizes are passed.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let alive = GetExitCodeProcess(process, &mut code).is_ok()
            && code == STILL_ACTIVE.0 as u32
            && is_pace_host(process);
        let _ = CloseHandle(process);
        alive
    }
}

/// Whether the process's program is named pace-host.exe.
///
/// # Safety
///
/// `process` must be a live handle with query access.
unsafe fn is_pace_host(process: HANDLE) -> bool {
    let mut name = [0u16; 1024];
    let mut len = name.len() as u32;
    // SAFETY: the buffer and its length match; the caller vouches for
    // the handle.
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(name.as_mut_ptr()),
            &mut len,
        )
    }
    .is_ok();
    ok && String::from_utf16_lossy(&name[..len as usize])
        .to_ascii_lowercase()
        .ends_with("pace-host.exe")
}

/// Ends `pid` if it is a pace-host process.
fn terminate_host(pid: u32) {
    // SAFETY: the handle is checked and closed.
    unsafe {
        if let Ok(process) = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        ) {
            if is_pace_host(process) {
                let _ = TerminateProcess(process, 1);
            }
            let _ = CloseHandle(process);
        }
    }
}

/// Sends the host's output to the log, with no console window.
pub fn prepare_child(cmd: &mut Command, _: &[String], data_dir: &Path) -> Option<Display> {
    let log = log_path(data_dir);
    super::rotate(&log);
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
    {
        Ok(file) => {
            if let Ok(copy) = file.try_clone() {
                cmd.stdout(copy);
            }
            cmd.stderr(file);
        }
        Err(e) => tracing::warn!("cannot open the log {}: {e}", log.display()),
    }
    cmd.creation_flags(CREATE_NO_WINDOW.0);
    None
}

/// Ties the host's life to the supervisor's: when the supervisor ends,
/// however it ends, Windows ends the host too, so ending the task never
/// leaves a host running that nothing watches.
/// Lets go of the console window Windows opened for the supervisor at
/// sign-in, which then closes: the supervisor and the host write to the
/// log, not a console.
pub fn detach_console() {
    // SAFETY: no arguments; failing (no console) is harmless.
    let _ = unsafe { windows::Win32::System::Console::FreeConsole() };
}

pub fn adopt(child: &std::process::Child) {
    static JOB: std::sync::OnceLock<Option<isize>> = std::sync::OnceLock::new();
    let job = JOB.get_or_init(|| {
        // SAFETY: the job handle is kept for the life of the process
        // on purpose: closing it is what ends the children. The limit
        // structure is a local whose size is passed.
        unsafe {
            let job = CreateJobObjectW(None, None).ok()?;
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            // Breakaway: an updater the host starts must outlive the
            // restart it asks for (`pace update`).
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
        // SAFETY: both handles are live: the job's is kept above, and
        // the child's belongs to `child`, which outlives this call.
        let assigned = unsafe {
            AssignProcessToJobObject(HANDLE(*job as *mut _), HANDLE(child.as_raw_handle()))
        };
        if let Err(e) = assigned {
            tracing::debug!("the host was not tied to the supervisor: {e}");
        }
    }
}
