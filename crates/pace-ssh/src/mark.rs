//! The mark a system puts on what came from another computer, so that it
//! warns before the file is opened: the Mark of the Web on Windows (a
//! `Zone.Identifier` stream saying the Internet zone) and the quarantine
//! attribute on macOS, which Gatekeeper checks. Other systems have no such
//! mark, and nothing is done there.
//!
//! A computer in the fleet is trusted to connect, not to vouch for each
//! file it holds: a program that came from one is treated as a download.

use std::{io, path::Path};

/// Marks `path` as having come from another computer. A volume that has
/// no place for the mark (FAT, an exFAT stick) says so as an error, which
/// the caller logs: the file is still the person's.
pub fn from_another_computer(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::io::Write;
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        std::fs::File::create(stream)?.write_all(b"[ZoneTransfer]\r\nZoneId=3\r\n")
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // Flags (downloaded, not yet approved); when; which program.
        let value = format!("0081;{seconds:08x};Pace Remote;");
        // SAFETY: both strings are NUL-terminated and live through the
        // call, and `value` is valid for the length given.
        let set = unsafe {
            libc::setxattr(
                name.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        if set == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        Ok(())
    }
}
