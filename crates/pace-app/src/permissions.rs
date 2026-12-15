//! The permissions this app holds itself, measured for the Permissions
//! page (`pace_client::permissions`): a computer's microphone, for Use My
//! Microphone. Each is the system's answer for this program, asked just
//! now. The host's own are measured by the host
//! (`pace-host doctor --permissions`).

use pace_client::permissions::{Found, Grant, Holder, Measured};

/// What this app holds now.
pub fn measure() -> Vec<Measured> {
    let mut out = Vec::new();
    if let Some(found) = microphone() {
        out.push(Measured {
            grant: Grant::Microphone,
            holder: Holder::App,
            found,
            program: String::new(),
            detail: String::new(),
        });
    }
    out
}

/// macOS's answer for this app's microphone: AVFoundation's status for it,
/// which is what macOS enforces for this program.
#[cfg(target_os = "macos")]
fn microphone() -> Option<Found> {
    use objc2::{msg_send, runtime::AnyClass};
    use objc2_foundation::NSString;
    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}
    let class = AnyClass::get(c"AVCaptureDevice")?;
    // AVMediaTypeAudio's value.
    let audio = NSString::from_str("soun");
    // SAFETY: a class method taking an NSString and returning an
    // NSInteger (AVAuthorizationStatus); it only reads this program's
    // standing.
    let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: &*audio] };
    Some(match status {
        0 => Found::NotAsked,
        3 => Found::Allowed,
        _ => Found::Missing,
    })
}

/// Windows' answer: its privacy switches for the microphone, all apps'
/// and desktop apps', which Windows itself goes by.
#[cfg(windows)]
fn microphone() -> Option<Found> {
    const STORE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\CapabilityAccessManager\\ConsentStore\\microphone";
    let denied = |key: &str| read_value(key).is_some_and(|v| v.eq_ignore_ascii_case("Deny"));
    Some(
        if denied(STORE) || denied(&format!("{STORE}\\NonPackaged")) {
            Found::Missing
        } else {
            Found::Allowed
        },
    )
}

#[cfg(windows)]
fn read_value(key: &str) -> Option<String> {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
        core::HSTRING,
    };
    let (key, name) = (HSTRING::from(key), HSTRING::from("Value"));
    let mut buf = [0u16; 64];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: reads one string value of this user's own key into `buf`,
    // whose size in bytes `len` says.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if read.is_err() {
        return None;
    }
    let chars = (len as usize / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..chars]))
}

/// A Linux desktop asks nothing of a program for its microphone.
#[cfg(not(any(target_os = "macos", windows)))]
fn microphone() -> Option<Found> {
    None
}
