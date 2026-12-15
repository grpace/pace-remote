//! Setting the time on a file or a folder, which every system opens a
//! little differently: Windows opens a folder only with a flag for it, and
//! needs the right to write attributes rather than to read.

use std::{fs, io, path::Path, time::Duration};

/// Opens `path`, a file or a folder, to set its times.
pub fn open(path: &Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        fs::OpenOptions::new()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
    }
    #[cfg(not(windows))]
    {
        fs::File::open(path)
    }
}

/// Sets the modified time of `path` to `seconds` since 1970.
pub fn set_modified(path: &Path, seconds: u64) -> io::Result<()> {
    open(path)?.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(seconds))
}
