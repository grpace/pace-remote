//! The host: shares this computer's screen with its fleet's viewers.
//!
//! Linux (X11 or Wayland, or a system service at the console), Windows
//! (in the signed-in session, or a service), and macOS. Encodes on the
//! GPU where one works (NVENC on NVIDIA; VA-API on Linux; AMF, Quick Sync
//! and Media Foundation on Windows; VideoToolbox on macOS), and otherwise
//! in software with Cisco's OpenH264. The commands are the same
//! everywhere; what differs is reached through `platform`.

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod agents;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod audio;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod audit;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod awake;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod brake;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod clipboard;
mod codec;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod composite;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod connected;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod display;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod doctor;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod drag;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod dualshock4;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod encode;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod files;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod focus;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod gamepad;
mod guests;
#[cfg(target_os = "linux")]
mod headless;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod host;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod hostkey;
#[cfg(target_os = "linux")]
mod keymap;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod microphone;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod overlay;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod picture;
mod platform;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod rate;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod reached;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod router;
#[cfg(target_os = "linux")]
mod seat_rule;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod service;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod session;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod settings;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod share;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod sign;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod ssh_gate;
mod ssh_host;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod steer;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod system;
#[cfg(target_os = "linux")]
mod uhid;
#[cfg(target_os = "linux")]
mod uinput;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod unattended;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod update;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod viewing;
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod vram;
#[cfg(target_os = "linux")]
mod wayland;
mod witness;
#[cfg(target_os = "linux")]
mod x11;
// Its Windows calls build on Windows only; its tables and arithmetic build
// on Linux too, so their tests run there.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows;

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn main() {
    eprintln!("pace-host runs on Linux, Windows and macOS only so far.");
    std::process::exit(1);
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn main() {
    let _timer = pace_network::high_res_timer();
    #[cfg(target_os = "macos")]
    system::install::become_account_if_asked();
    #[cfg(target_os = "macos")]
    pace_clipboard::mac::keeper_if_asked();
    if let Err(e) = host::main() {
        let called = std::env::var("PACE_CALLED_AS").ok();
        eprintln!(
            "{}",
            pace_protocol::text::error_line("pace-host", called.as_deref(), &format!("{e:#}"))
        );
        end(1);
    }
    end(0);
}

/// Ends the process. While a thread may still be in an NVENC call (an
/// encoder that took longer to close or open than the stop waits,
/// `picture::Hub::stop`), it ends without running the exit handlers:
/// NVENC's own (Linux) joins a worker of its library while the call waits
/// on a lock of the same library, and neither ends. On Windows it ends
/// without the libraries' detach routines, for the same reason. The
/// system takes back what the encoder held either way.
#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
fn end(code: i32) -> ! {
    if encode::nvenc_busy() {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: ends the process at once; nothing runs after it.
        #[cfg(unix)]
        unsafe {
            libc::_exit(code)
        };
        // SAFETY: this process's own pseudo-handle; ends it at once, without
        // the libraries' detach routines.
        #[cfg(windows)]
        let _ = unsafe {
            ::windows::Win32::System::Threading::TerminateProcess(
                ::windows::Win32::System::Threading::GetCurrentProcess(),
                code as u32,
            )
        };
    }
    std::process::exit(code)
}

/// Ctrl+C, or on Unix the SIGTERM a service manager sends to stop or
/// restart the host (an update, a reboot, `systemctl restart`).
async fn stop_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    // The Windows service is stopped by the service manager.
    #[cfg(windows)]
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = windows::winservice::stop_requested() => {}
    }
    #[cfg(not(windows))]
    let _ = tokio::signal::ctrl_c().await;
}
