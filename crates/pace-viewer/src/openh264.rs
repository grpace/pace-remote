//! The host's OpenH264 rule, applied where FFmpeg would decode H.264
//! through OpenH264 (Fedora's `ffmpeg-free` has no other H.264 decoder):
//! only a library Cisco distributed is used (`pace_openh264`).

use std::{
    ffi::{CStr, c_char},
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

unsafe extern "C" {
    fn pace_dec_h264_name() -> *const c_char;
    fn pace_dec_h264_through_openh264();
}

/// Testing only (`--simulate-openh264`): treat FFmpeg's H.264 decoder as
/// OpenH264's, on a build that has its own.
static SIMULATE: AtomicBool = AtomicBool::new(false);

/// Testing only (`--simulate-openh264`): from now on FFmpeg's H.264
/// decoder is treated as OpenH264's, and H.264 is decoded through
/// OpenH264 where this FFmpeg has that decoder beside its own.
pub fn simulate() {
    SIMULATE.store(true, Ordering::Relaxed);
    // SAFETY: the shim sets a flag its decoder lookup reads; this is
    // called once, before any decoder is opened.
    unsafe { pace_dec_h264_through_openh264() }
}

/// Whether FFmpeg decodes H.264 through OpenH264 here.
pub fn decodes_through_openh264() -> bool {
    if SIMULATE.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: the shim returns NULL or the name of a codec FFmpeg holds
    // for the life of the process.
    let name = unsafe { pace_dec_h264_name() };
    !name.is_null() && unsafe { CStr::from_ptr(name) }.to_bytes() == b"libopenh264"
}

/// The OpenH264 libraries in this process, or, before one is loaded, the
/// ones the system's loader would find.
#[cfg(target_os = "linux")]
fn libraries() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_to_string("/proc/self/maps")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_whitespace().nth(5))
        .filter(|path| {
            path.rsplit('/')
                .next()
                .is_some_and(|file| file.starts_with("libopenh264"))
        })
        .map(PathBuf::from)
        .collect();
    found.sort();
    found.dedup();
    if found.is_empty() {
        found = [
            "/usr/lib64/libopenh264.so.8",
            "/usr/lib/x86_64-linux-gnu/libopenh264.so.8",
            "/usr/lib/aarch64-linux-gnu/libopenh264.so.8",
            "/usr/lib/libopenh264.so.8",
            "/usr/local/lib64/libopenh264.so.8",
            "/usr/local/lib/libopenh264.so.8",
        ]
        .iter()
        .filter_map(|path| std::fs::canonicalize(path).ok())
        .collect();
    }
    found
}

#[cfg(not(target_os = "linux"))]
fn libraries() -> Vec<PathBuf> {
    Vec::new()
}

/// Why H.264 is not decoded here, when FFmpeg would do it through an
/// OpenH264 library Cisco did not distribute. A sentence.
pub fn refusal() -> Option<&'static str> {
    static ANSWER: OnceLock<Option<String>> = OnceLock::new();
    ANSWER
        .get_or_init(|| {
            if !decodes_through_openh264() {
                return None;
            }
            libraries().into_iter().find_map(|path| {
                let why = pace_openh264::examine(&path).err()?;
                Some(format!(
                    "This computer's FFmpeg decodes H.264 with {}, which can't be used: {why}. \
                     Cisco's patent license covers only a binary Cisco distributes. Install \
                     Cisco's OpenH264 (on Fedora, `sudo dnf install openh264`), or an FFmpeg with \
                     its own H.264 decoder.",
                    path.display()
                ))
            })
        })
        .as_deref()
}
