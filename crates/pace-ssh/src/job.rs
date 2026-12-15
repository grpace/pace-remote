//! Windows: a command run over SSH, with everything it starts, in a job
//! object of its own, so that a login that ends before the command does
//! (a grant revoked, a device removed, the client gone) ends all of it, as
//! a process group does on Linux and macOS (`server::EndGroup`). Killing
//! the shell alone left what it started running: `cmd /C "ping -t …"`
//! leaves `ping`.
//!
//! A command that ends by itself leaves what it started on purpose
//! (`start /b …`) running, as with any SSH server: the job is let go then,
//! not ended. Windows 8 and later nest jobs, so this works when the host
//! itself runs in one (the sign-in task's supervisor holds it in a job).

use std::os::windows::io::RawHandle;
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject},
        Threading::{CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME},
    },
};

/// The creation flag that starts a command suspended, so that it is in
/// its job before it can start anything ([`Job::start`]).
pub(crate) const SUSPENDED: u32 = CREATE_SUSPENDED.0;

/// A command's job, ended when this is dropped while it is armed.
pub(crate) struct Job {
    handle: HANDLE,
    armed: bool,
}

// SAFETY: a job handle is a kernel handle, usable from any thread.
unsafe impl Send for Job {}

impl Job {
    /// Puts `process`, started with [`SUSPENDED`], in a job of its own,
    /// then lets it run. With no job (Windows refused one) the command
    /// still runs, and a login that ends kills it alone, as before. An
    /// error only when it could not be let run: then the caller kills it.
    pub(crate) fn start(process: RawHandle, pid: u32) -> std::io::Result<Option<Self>> {
        let job = Self::adopt(process);
        resume(pid)?;
        Ok(job)
    }

    /// Puts a process already running in a job of its own. What it
    /// started before this are not in it: for a shell in a pseudo-
    /// terminal, whose console ends what is attached to it anyway.
    pub(crate) fn adopt(process: RawHandle) -> Option<Self> {
        // SAFETY: a new, unnamed job with default security; its handle is
        // owned by the `Job` made from it and closed once, in `drop`.
        let handle = match unsafe { CreateJobObjectW(None, None) } {
            Ok(handle) => handle,
            Err(e) => {
                tracing::debug!("SSH: no job for a command: {e}");
                return None;
            }
        };
        let job = Self {
            handle,
            armed: true,
        };
        // SAFETY: both handles are live: the job's is owned above, and
        // the process's belongs to the caller's child, which outlives
        // this call.
        if let Err(e) = unsafe { AssignProcessToJobObject(job.handle, HANDLE(process)) } {
            tracing::debug!("SSH: a command was not put in a job: {e}");
            let mut job = job;
            job.armed = false;
            return None;
        }
        Some(job)
    }

    /// The command ended by itself: what it left running stays.
    pub(crate) fn let_go(&mut self) {
        self.armed = false;
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // SAFETY: the handle is this job's, owned here and closed once.
        unsafe {
            if self.armed {
                let _ = TerminateJobObject(self.handle, 1);
            }
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Lets the process `pid`, started suspended, run: its one thread
/// resumed.
fn resume(pid: u32) -> std::io::Result<()> {
    // SAFETY: the snapshot and thread handles are opened and closed here,
    // each once; the entry is a local whose size is set as Windows asks.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?;
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut resumed = false;
        let mut found = Thread32First(snapshot, &mut entry);
        while found.is_ok() {
            if entry.th32OwnerProcessID == pid
                && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
            {
                resumed |= ResumeThread(thread) != u32::MAX;
                let _ = CloseHandle(thread);
            }
            found = Thread32Next(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
        if resumed {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "the command (process {pid}) was started and couldn't be let run"
            )))
        }
    }
}
