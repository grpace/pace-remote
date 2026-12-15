//! Where this program runs: its Windows session, whether it is elevated,
//! and which desktop has the input. `doctor` and the firewall command use
//! these to say what will and will not work.

use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        StationsAndDesktops::{
            CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
            OpenInputDesktop, UOI_NAME,
        },
        Threading::{GetCurrentProcess, GetCurrentProcessId, OpenProcessToken},
    },
};

/// The Windows session this process runs in. Session 0 holds services and
/// has no desktop anyone sees.
pub fn session_id() -> Option<u32> {
    let mut id = 0;
    // SAFETY: an out-pointer to a local.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) }
        .ok()
        .map(|()| id)
}

/// Whether this process runs with an administrator's full rights (elevated
/// through UAC, or as SYSTEM).
pub fn is_elevated() -> bool {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process, and an out-pointer to a
    // local; the token is closed below.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: the buffer is a TOKEN_ELEVATION and its size is what is
    // passed; the token was opened above with query access.
    let read = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    // SAFETY: the token opened above, closed once.
    let _ = unsafe { CloseHandle(token) };
    read.is_ok() && elevation.TokenIsElevated != 0
}

/// Which desktop receives input now.
pub enum InputDesktop {
    /// The user's desktop: injected input lands.
    Default,
    /// Another desktop, by name: `Winlogon` for the sign-in, lock and UAC
    /// screens. Injected input is refused until it goes away.
    Secure(String),
    /// It cannot be opened, which happens outside the signed-in session.
    Unavailable(String),
}

pub fn input_desktop() -> InputDesktop {
    // SAFETY: plain flags; the handle is closed below.
    let desk =
        match unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) } {
            Ok(desk) => desk,
            Err(e) => return InputDesktop::Unavailable(e.message()),
        };
    let mut name = [0u16; 64];
    let mut needed = 0;
    // SAFETY: the buffer and its size in bytes are passed together; the
    // desktop handle is live until closed below.
    let read = unsafe {
        GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            Some(&mut needed),
        )
    };
    // SAFETY: the handle opened above, closed once.
    let _ = unsafe { CloseDesktop(desk) };
    if let Err(e) = read {
        return InputDesktop::Unavailable(e.message());
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..len]);
    if name.eq_ignore_ascii_case("Default") {
        InputDesktop::Default
    } else {
        InputDesktop::Secure(name)
    }
}

/// What `follow` found.
pub struct Followed {
    /// The thread moved to another desktop: what it captured or held on
    /// the old one is stale.
    pub switched: bool,
    /// The desktop that has the keyboard, when this process may know.
    pub desktop: Option<super::policy::Desktop>,
}

thread_local! {
    /// The desktop handle this thread opened and moved to, kept open
    /// while the thread is on it.
    static MOVED_TO: std::cell::Cell<Option<isize>> = const { std::cell::Cell::new(None) };
}

fn desktop_name(desk: windows::Win32::System::StationsAndDesktops::HDESK) -> Option<String> {
    let mut name = [0u16; 64];
    let mut needed = 0;
    // SAFETY: the buffer and its size in bytes are passed together; the
    // caller's handle is live.
    unsafe {
        GetUserObjectInformationW(
            HANDLE(desk.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            Some(&mut needed),
        )
    }
    .ok()?;
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    Some(String::from_utf16_lossy(&name[..len]))
}

/// Moves the calling thread to the desktop that has the keyboard, if it
/// is not on it already. A helper calls this before it captures or
/// injects: `SendInput`, Desktop Duplication and the cursor all work only
/// on the thread's own desktop, and the keyboard's desktop changes at a
/// lock, a UAC prompt, a sign-in and a sign-out.
///
/// Only SYSTEM may open `Winlogon`; a helper with the user's token is
/// refused there, stays where it is, and reports the secure desktop.
/// A thread that owns a window cannot move; none of the helpers' do.
pub fn follow() -> Followed {
    use super::policy::Desktop;
    use windows::Win32::{
        Foundation::GENERIC_ALL,
        System::{
            StationsAndDesktops::{GetThreadDesktop, HDESK, SetThreadDesktop},
            Threading::GetCurrentThreadId,
        },
    };
    let kind = |name: &str| {
        if name.eq_ignore_ascii_case("Default") {
            Desktop::Default
        } else {
            Desktop::Secure
        }
    };
    // SAFETY: plain flags; the handle is closed below or kept in MOVED_TO.
    let input = match unsafe {
        OpenInputDesktop(
            DESKTOP_CONTROL_FLAGS(0),
            false,
            windows::Win32::System::StationsAndDesktops::DESKTOP_ACCESS_FLAGS(GENERIC_ALL.0),
        )
    } {
        Ok(desk) => desk,
        // Refused: the secure desktop, seen from a process that is not
        // SYSTEM. (Outside a session with a screen it fails too; no
        // helper runs there.)
        Err(_) => {
            return Followed {
                switched: false,
                desktop: Some(Desktop::Secure),
            };
        }
    };
    let close = |desk: HDESK| {
        // SAFETY: a desktop handle this function opened, closed once.
        let _ = unsafe { CloseDesktop(desk) };
    };
    let Some(wanted) = desktop_name(input) else {
        close(input);
        return Followed {
            switched: false,
            desktop: None,
        };
    };
    // SAFETY: the thread's own desktop; the handle is not ours to close.
    let current = unsafe { GetThreadDesktop(GetCurrentThreadId()) }
        .ok()
        .and_then(desktop_name);
    if current.as_deref() == Some(wanted.as_str()) {
        close(input);
        return Followed {
            switched: false,
            desktop: Some(kind(&wanted)),
        };
    }
    // SAFETY: a desktop handle opened above with full access.
    match unsafe { SetThreadDesktop(input) } {
        Ok(()) => {
            if let Some(old) = MOVED_TO.replace(Some(input.0 as isize)) {
                close(HDESK(old as *mut _));
            }
            tracing::info!(
                "the keyboard is on the {wanted} desktop now (it was {}); following it",
                current.as_deref().unwrap_or("another")
            );
            Followed {
                switched: true,
                desktop: Some(kind(&wanted)),
            }
        }
        Err(e) => {
            close(input);
            tracing::debug!("could not move to the {wanted} desktop: {e}");
            Followed {
                switched: false,
                desktop: Some(kind(&wanted)),
            }
        }
    }
}
