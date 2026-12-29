//! A bug that panics, on any thread, is logged and written down in the
//! app's folder (`crash.txt`, with a backtrace), and the app says so: at
//! once while it still runs, or at its next start when the panic ended it.
//! Started from a menu, nobody sees what it printed, and a window that
//! vanished would say nothing at all.

use crate::ops::Problem;
use pace_network::lock::Locked;
use std::{
    path::PathBuf,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static NOTED: AtomicBool = AtomicBool::new(false);
/// The window, which draws nothing at rest, to be told of one.
static WINDOW: Mutex<Option<eframe::egui::Context>> = Mutex::new(None);

/// The window that says so while the app runs.
pub fn tell(ctx: &eframe::egui::Context) {
    *WINDOW.locked() = Some(ctx.clone());
}

/// From now on every panic is logged and written down in `app_dir`.
pub fn note_panics(app_dir: PathBuf) {
    let _ = FOLDER.set(app_dir.clone());
    pace_network::log::tell_panics(move |line| {
        tracing::error!("{line}");
        let _ = std::fs::create_dir_all(&app_dir);
        let _ = std::fs::write(
            app_dir.join("crash.txt"),
            format!(
                "{line}\n\nPace Remote {}\n{}\n",
                env!("CARGO_PKG_VERSION"),
                std::backtrace::Backtrace::force_capture()
            ),
        );
        NOTED.store(true, Ordering::Relaxed);
        // From a thread of its own: the one that panicked may hold what the
        // window's needs.
        std::thread::spawn(|| {
            if let Some(ctx) = &*WINDOW.locked() {
                ctx.request_repaint();
            }
        });
    });
}

/// What a panic left, said once: what was there at the start, then each
/// one noted while the app runs. Kept afterwards as `last-crash.txt`.
pub fn take(start: bool) -> Option<Problem> {
    if !NOTED.swap(false, Ordering::Relaxed) && !start {
        return None;
    }
    let folder = FOLDER.get()?;
    let note = folder.join("crash.txt");
    let said = std::fs::read_to_string(&note).ok()?;
    let kept = folder.join("last-crash.txt");
    let _ = std::fs::rename(&note, &kept);
    let line = said.lines().next().unwrap_or_default();
    let mut words = line.chars();
    let line: String = words
        .next()
        .map(|first| first.to_uppercase().chain(words).collect())
        .unwrap_or_default();
    Some(Problem::new(
        "Pace Remote Ran Into a Bug",
        format!(
            "{line}. What it noted is in {}: please send it with a report if this happens again.",
            kept.display()
        ),
    ))
}
