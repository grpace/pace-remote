//! Keeping the sign's icon out of Windows 11's overflow.

/// Windows 11 puts a new notification-area icon behind the overflow arrow,
/// where a sign is no sign. Explorer lists each icon under
/// `HKCU\\Control Panel\\NotifyIconSettings`: this one is marked as shown
/// on the taskbar the first time. Once `IsPromoted` is there the choice is
/// the person's (Settings, Taskbar, Other System Tray Icons), and stays.
/// True when there is nothing more to do.
pub fn promote_icon() -> bool {
    use windows::{
        Win32::{
            Foundation::ERROR_SUCCESS,
            System::Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, REG_DWORD,
                RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
            },
        },
        core::{HSTRING, PCWSTR, PWSTR, w},
    };
    let Ok(exe) = std::env::current_exe() else {
        return true;
    };
    let exe = exe.to_string_lossy().to_lowercase();
    let is_this_program = |listed: &str| {
        let listed = listed.to_lowercase();
        // A path under a known folder is stored as `{GUID}\rest`.
        match listed.strip_prefix('{').and_then(|l| l.split_once('}')) {
            Some((_, rest)) => exe.ends_with(rest),
            None => listed == exe,
        }
    };
    let mut list = HKEY::default();
    // SAFETY: every pointer is to a local that outlives its call, each
    // buffer's length is passed with it, and each key opened is closed.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\NotifyIconSettings"),
            None,
            KEY_READ,
            &mut list,
        ) != ERROR_SUCCESS
        {
            // Windows 10 has no such list, and no overflow by default.
            return true;
        }
        let mut done = false;
        let mut index = 0;
        loop {
            let mut name = [0u16; 64];
            let mut length = name.len() as u32;
            if RegEnumKeyExW(
                list,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut length,
                None,
                None,
                None,
                None,
            ) != ERROR_SUCCESS
            {
                break;
            }
            index += 1;
            let name = HSTRING::from_wide(&name[..length as usize]);
            let mut icon = HKEY::default();
            if RegOpenKeyExW(
                list,
                PCWSTR(name.as_ptr()),
                None,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                &mut icon,
            ) != ERROR_SUCCESS
            {
                continue;
            }
            let mut path = [0u16; 1024];
            let mut bytes = size_of_val(&path) as u32;
            let read = RegQueryValueExW(
                icon,
                w!("ExecutablePath"),
                None,
                None,
                Some(path.as_mut_ptr().cast()),
                Some(&mut bytes),
            );
            let chars = (bytes as usize / 2).min(path.len());
            let listed = String::from_utf16_lossy(&path[..chars]);
            if read == ERROR_SUCCESS && is_this_program(listed.trim_end_matches('\0')) {
                done = true;
                let chosen = RegQueryValueExW(icon, w!("IsPromoted"), None, None, None, None);
                if chosen != ERROR_SUCCESS {
                    let shown = 1u32.to_le_bytes();
                    let _ = RegSetValueExW(icon, w!("IsPromoted"), None, REG_DWORD, Some(&shown));
                }
            }
            let _ = RegCloseKey(icon);
        }
        let _ = RegCloseKey(list);
        done
    }
}
