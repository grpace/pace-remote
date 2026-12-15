//! Whether the system counts this computer's connection as metered: one
//! that costs by the byte, such as a phone's hotspot or a plan with a cap.
//! The viewer tells the host, which then sends nothing extra to learn the
//! network and starts lower (`Hello::metered`, `Control::Metered`).
//!
//! Each system is asked in its own way: NetworkManager on Linux, the
//! connection's cost on Windows, the network path on a Mac. `--metered`
//! overrides them all.

use std::time::Duration;

/// How often the system is asked again while a session runs. A change of
/// network is rare and a host loses little by learning of it a few
/// seconds late.
pub const CHECK_EVERY: Duration = Duration::from_secs(10);

/// The system's word on this computer's connection, or `None` where it
/// has none to give (no NetworkManager, a system that does not answer).
/// May block for a moment: call it off the async threads.
pub fn system() -> Option<bool> {
    // Testing only: a file stands in for the system, "1" for metered, so a
    // change can be made without touching a real network setting.
    if let Some(path) = std::env::var_os("PACE_TEST_METERED_FILE").filter(|p| !p.is_empty()) {
        return Some(std::fs::read_to_string(path).is_ok_and(|text| text.trim() == "1"));
    }
    asked()
}

/// Tells `session`'s host how this computer's link stands, now and as it
/// changes while the session runs (a laptop moved to a phone's hotspot, a
/// connection marked metered), on a thread of its own that ends with the
/// session. `forced` is the person's own word that it is metered, which
/// stands whatever the system says.
pub fn follow(session: &std::sync::Arc<pace_client::Session>, forced: bool) {
    if forced {
        tracing::info!("this computer's link is metered: the host will send nothing extra");
        return session.set_metered(true);
    }
    let session = std::sync::Arc::downgrade(session);
    let _ = std::thread::Builder::new()
        .name("metered".into())
        .spawn(move || {
            let mut said = None;
            loop {
                let now = system();
                let Some(session) = session.upgrade().filter(|s| !s.closed()) else {
                    return;
                };
                // No word from the system changes nothing.
                if let Some(now) = now.filter(|now| said != Some(*now)) {
                    if said.is_some() || now {
                        tracing::info!(
                            "this computer's link is {} metered: the host is told",
                            if now { "now" } else { "no longer" }
                        );
                    }
                    said = Some(now);
                    session.set_metered(now);
                }
                drop(session);
                std::thread::sleep(CHECK_EVERY);
            }
        });
}

/// NetworkManager's word for the primary connection: metered, or guessed
/// metered, as for a phone's hotspot.
#[cfg(target_os = "linux")]
fn asked() -> Option<bool> {
    // `u 1` metered, `u 3` guessed metered; 2 and 4 not; 0 unknown.
    let out = std::process::Command::new("busctl")
        .args([
            "--system",
            "get-property",
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
            "Metered",
        ])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "u 1" | "u 3" => Some(true),
        "u 2" | "u 4" => Some(false),
        _ => None,
    }
}

/// The network path's "expensive" flag (cellular, a phone's hotspot) or
/// its "constrained" one (Low Data Mode), as the iPhone app reads them
/// (`shim/metered_mac.m`).
#[cfg(target_os = "macos")]
fn asked() -> Option<bool> {
    unsafe extern "C" {
        fn pace_path_metered() -> std::ffi::c_int;
    }
    // SAFETY: the shim takes no arguments and keeps its own state; it may
    // be called from any thread.
    match unsafe { pace_path_metered() } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// The cost Windows gives the connection the internet is reached by: what
/// Settings calls a metered connection, a mobile plan, roaming, or a plan
/// past its limit.
#[cfg(windows)]
fn asked() -> Option<bool> {
    use windows::Win32::{
        Networking::NetworkListManager::{
            INetworkCostManager, NLM_CONNECTION_COST_FIXED, NLM_CONNECTION_COST_OVERDATALIMIT,
            NLM_CONNECTION_COST_ROAMING, NLM_CONNECTION_COST_VARIABLE, NetworkListManager,
        },
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        },
    };
    // SAFETY: COM is initialized on this thread for the length of the call
    // and left as it was found; the manager is released before that, and
    // `cost` is a valid place for its answer. A null address asks about
    // the connection the internet is reached by.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED);
        let cost = (|| {
            let manager: INetworkCostManager =
                CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
            let mut cost = 0u32;
            manager.GetCost(&mut cost, std::ptr::null()).ok()?;
            Some(cost)
        })();
        // Only an initialization that succeeded is undone; a thread already
        // set up another way is left alone.
        if initialized.is_ok() {
            CoUninitialize();
        }
        let metered = (NLM_CONNECTION_COST_FIXED.0
            | NLM_CONNECTION_COST_VARIABLE.0
            | NLM_CONNECTION_COST_ROAMING.0
            | NLM_CONNECTION_COST_OVERDATALIMIT.0) as u32;
        // 0 is "unknown": no word at all.
        cost.filter(|cost| *cost != 0)
            .map(|cost| cost & metered != 0)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn asked() -> Option<bool> {
    None
}
