//! Ctrl+Alt+Del, the secure attention sequence. Windows takes it from
//! the keyboard driver and from `SendSAS` only, never from `SendInput`,
//! and honors `SendSAS` from a service only when the policy "Disable or
//! enable software Secure Attention Sequence" allows services.

use anyhow::Context;
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::{
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Registry::{
                HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_DWORD,
                REG_OPTION_NON_VOLATILE, RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyExW,
                RegDeleteValueW, RegGetValueW, RegSetValueExW,
            },
        },
    },
    core::{s, w},
};

const POLICIES: windows::core::PCWSTR =
    w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System");
const VALUE: windows::core::PCWSTR = w!("SoftwareSASGeneration");

/// Asks Windows for the secure attention sequence at the console. Does
/// nothing visible when the policy does not allow services to.
pub fn send() -> anyhow::Result<()> {
    // SAFETY: a system library by name, and a function it documents:
    // `void SendSAS(BOOL AsUser)`. The library stays loaded.
    unsafe {
        let library = LoadLibraryW(w!("sas.dll")).context("cannot load sas.dll")?;
        let function = GetProcAddress(library, s!("SendSAS")).context("sas.dll has no SendSAS")?;
        let send: unsafe extern "system" fn(i32) = std::mem::transmute(function);
        send(0);
    }
    if !allowed() {
        anyhow::bail!(
            "Windows' policy does not let a service send it (SoftwareSASGeneration is {}). \
             `pace doctor` says how to allow it",
            policy().map_or_else(|| "not set".to_owned(), |v| v.to_string())
        );
    }
    Ok(())
}

/// The policy's value: 0 nobody, 1 services, 2 ease of access programs,
/// 3 both; `None` when it is not set, which Windows reads as nobody.
pub fn policy() -> Option<u32> {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the buffer is a u32 and its size is passed.
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            POLICIES,
            VALUE,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    (read == ERROR_SUCCESS).then_some(value)
}

/// Whether a service may send the sequence.
pub fn allowed() -> bool {
    policy().is_some_and(|v| v & 1 != 0)
}

fn policies_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> anyhow::Result<HKEY> {
    let mut key = HKEY::default();
    // SAFETY: an out-pointer to a local; the key is closed by the caller.
    let opened = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            POLICIES,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            access,
            None,
            &mut key,
            None,
        )
    };
    opened
        .ok()
        .context("cannot open Windows' system policies")?;
    Ok(key)
}

/// Lets services send the sequence, keeping whatever else the policy
/// allowed. Returns the value it had (`None`: not set), for `restore`.
pub fn allow() -> anyhow::Result<Option<u32>> {
    let before = policy();
    if before.is_some_and(|v| v & 1 != 0) {
        return Ok(before);
    }
    let value = before.unwrap_or(0) | 1;
    let key = policies_key(KEY_SET_VALUE | KEY_QUERY_VALUE)?;
    // SAFETY: a live key, and a u32 passed as its four bytes.
    let set = unsafe {
        let set = RegSetValueExW(key, VALUE, None, REG_DWORD, Some(&value.to_le_bytes()));
        let _ = RegCloseKey(key);
        set
    };
    set.ok().context("cannot set the Ctrl+Alt+Del policy")?;
    Ok(before)
}

/// Puts the policy back as `allow` found it.
pub fn restore(before: Option<u32>) -> anyhow::Result<()> {
    let key = policies_key(KEY_SET_VALUE)?;
    // SAFETY: a live key, closed once.
    let done = unsafe {
        let done = match before {
            Some(value) => RegSetValueExW(key, VALUE, None, REG_DWORD, Some(&value.to_le_bytes())),
            None => match RegDeleteValueW(key, VALUE) {
                e if e == ERROR_FILE_NOT_FOUND => ERROR_SUCCESS,
                e => e,
            },
        };
        let _ = RegCloseKey(key);
        done
    };
    done.ok().context("cannot put the Ctrl+Alt+Del policy back")
}
