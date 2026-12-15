//! This machine's name, as the other end of a session shows it.

/// The machine's host name without a `.local` suffix, or `None` when the
/// system has none.
pub fn hostname() -> Option<String> {
    #[cfg(target_os = "linux")]
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname").ok();
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").ok();
    #[cfg(all(unix, not(target_os = "linux")))]
    let name = {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is writable for its length; gethostname
        // NUL-terminates within it when the name fits.
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() - 1) } == 0;
        ok.then(|| {
            let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
            String::from_utf8_lossy(&buf[..end]).into_owned()
        })
    };
    name.map(|s| s.trim().trim_end_matches(".local").to_owned())
        .filter(|s| !s.is_empty())
}
