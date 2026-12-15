//! Puts a computer's monitors back if the host dies with them blanked.
//!
//! The privacy screen changes things that outlive the process that
//! changed them: an X server keeps a brightness table set to black, and a
//! compositor keeps an output turned off. The session undoes them when it
//! ends, but a host that is killed or crashes undoes nothing, and its
//! owner would sit in front of a dark monitor with no way to see why.
//!
//! So whoever blanks a monitor first hands the way back (`Undo`) to a
//! watcher: this same program, started as `pace-host display-guard`,
//! holding one end of a pipe. It does nothing while the host lives. When
//! the pipe closes without the word that all is well, it runs the undo
//! and exits. Nothing is changed unless a watcher holds the way back: a
//! host that cannot start one leaves the screens as they are, and says so.
//!
//! The way back is also written down, in the host's own folder
//! (`screens-undo/`), for as long as it is held: a computer that loses
//! power, or a watcher killed with its host, leaves it there, and the next
//! host to start puts the screens back from it before anything else
//! (`replay_left`). Some desktops keep their monitor layout across a
//! restart (KDE writes it at once), and would otherwise come back changed.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

/// Where the ways back are written down: the host's folder's
/// `screens-undo`.
static RECORDS: OnceLock<PathBuf> = OnceLock::new();

/// Says where this host writes down the ways back.
pub fn set_record_dir(host_dir: &Path) {
    let _ = RECORDS.set(host_dir.join("screens-undo"));
}

/// Writes `undo` down for a host that may never put it back, and returns
/// where. `None` where there is nowhere to write (a host with no folder
/// told), which leaves the watcher alone holding it.
fn record(undo: &Undo) -> Option<PathBuf> {
    record_in(RECORDS.get()?, undo)
}

fn record_in(dir: &Path, undo: &Undo) -> Option<PathBuf> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!(
        "{}-{}.json",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    ));
    let json = serde_json::to_vec(undo).ok()?;
    match std::fs::write(&path, json) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::warn!("cannot write down how to put the screens back: {e}");
            None
        }
    }
}

/// Puts back what a host that is gone left changed and written down: its
/// watcher died with it (a computer that lost power, a killed process
/// group). Run as a host starts, before it changes anything itself; what
/// cannot be put back yet (no desktop to do it on) stays written down for
/// the next start.
pub fn replay_left() {
    if let Some(dir) = RECORDS.get() {
        replay_in(dir);
    }
}

fn replay_in(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|e| e.path()) {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let undo = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Undo>(&bytes).ok());
        let Some(undo) = undo else {
            tracing::warn!("{} is not a way back: removed", path.display());
            let _ = std::fs::remove_file(&path);
            continue;
        };
        match undo.run_after_host() {
            Ok(()) => {
                tracing::info!(
                    "put the screens back as a host that stopped left them ({})",
                    path.display()
                );
                let _ = std::fs::remove_file(&path);
            }
            Err(e) => tracing::warn!(
                "could not yet put the screens back as a host that stopped left them: {e:#}"
            ),
        }
    }
}

/// How to put back what the privacy screen changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Undo {
    /// Windows: where each monitor was, by device name, when a made screen
    /// became the primary one.
    #[cfg(windows)]
    WindowsLayout(Vec<super::windows::Placed>),
    /// Windows: the desktop as its own record has it (One Screen saves
    /// nothing over that record).
    #[cfg(windows)]
    WindowsDatabase,
    /// X11: each CRTC's brightness table as it was.
    #[cfg(target_os = "linux")]
    X11Gamma {
        display: Option<String>,
        tables: Vec<super::x11::Table>,
    },
    /// X11: a screen made for a viewer, taken away again.
    #[cfg(target_os = "linux")]
    X11Screen {
        display: Option<String>,
        back: super::x11::Back,
    },
    /// X11: the CRTCs, root window and primary output as they were before
    /// One Screen.
    #[cfg(target_os = "linux")]
    X11One {
        display: Option<String>,
        back: super::x11::OneBack,
    },
    /// Commands of the desktop's own (`kscreen-doctor`, `swaymsg`,
    /// `hyprctl`), run in order.
    #[cfg(target_os = "linux")]
    Commands(Vec<Vec<String>>),
    /// GNOME: the monitor layout as it was, for Mutter's `DisplayConfig`.
    #[cfg(target_os = "linux")]
    Gnome(super::desk::GnomeLayout),
}

impl Undo {
    #[cfg(target_os = "linux")]
    pub fn run(&self) -> anyhow::Result<()> {
        match self {
            Undo::X11Gamma { display, tables } => super::x11::restore_tables(display, tables),
            Undo::X11Screen { display, back } => super::x11::restore_screen(display, back),
            Undo::X11One { display, back } => super::x11::restore_one(display, back),
            Undo::Commands(commands) => {
                let mut first = None;
                for command in commands {
                    if let Err(e) = super::desk::run(command) {
                        first.get_or_insert(e);
                    }
                }
                first.map_or(Ok(()), Err)
            }
            Undo::Gnome(layout) => super::desk::gnome_apply(layout),
        }
    }

    /// The watcher's way of running it: the host has just gone, and what
    /// it held is still going with it.
    fn run_after_host(&self) -> anyhow::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            Undo::Gnome(layout) => super::desk::gnome_restore(layout),
            // Windows takes back the host's own mode as the host goes, and
            // a layout sent in that moment can be refused.
            #[cfg(windows)]
            Undo::WindowsLayout(places) => {
                let mut last = Ok(());
                for _ in 0..5 {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    last = super::windows::restore_after_host(places);
                    if last.is_ok() {
                        break;
                    }
                }
                last
            }
            #[cfg(windows)]
            Undo::WindowsDatabase => {
                let mut last = Ok(());
                for _ in 0..5 {
                    std::thread::sleep(std::time::Duration::from_millis(400));
                    last = super::windows::restore_database();
                    if last.is_ok() {
                        break;
                    }
                }
                last
            }
            #[cfg(target_os = "linux")]
            other => other.run(),
        }
    }
}

/// The watcher, while the host lives.
pub struct Guard {
    child: Child,
    pipe: Option<ChildStdin>,
    /// Where the way back is written down, until it is taken.
    record: Option<PathBuf>,
}

impl Guard {
    /// Starts the watcher and hands it `undo`. An error says why it could
    /// not, and the caller then changes nothing.
    pub fn arm(undo: &Undo) -> anyhow::Result<Self> {
        Self::start(undo).context(
            "the screens were left as they are, because the process that puts them back if the \
             host crashes would not start",
        )
    }

    fn start(undo: &Undo) -> anyhow::Result<Self> {
        // Written down before the watcher holds it, so no moment passes in
        // which nothing would put the screens back.
        let record = record(undo);
        let started = Self::spawn(undo, record.as_deref());
        if started.is_err()
            && let Some(path) = &record
        {
            let _ = std::fs::remove_file(path);
        }
        started.map(|mut guard| {
            guard.record = record;
            guard
        })
    }

    fn spawn(undo: &Undo, record: Option<&Path>) -> anyhow::Result<Self> {
        // An update may have replaced this program's file while it runs;
        // the kernel still has the one running.
        let exe = std::env::current_exe()
            .ok()
            .filter(|path| path.is_file())
            .unwrap_or_else(|| "/proc/self/exe".into());
        let mut command = Command::new(exe);
        command
            .arg("display-guard")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            /// `CREATE_NO_WINDOW`: no console flashes up for it.
            const NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(NO_WINDOW);
        }
        let mut child = command.spawn().context("cannot start it")?;
        let told = (|| {
            let mut pipe = child.stdin.take().context("it has no pipe")?;
            let mut line = serde_json::to_string(undo)?;
            line.push('\n');
            // Then where it is written down, which it removes once it has
            // put the screens back itself (an empty line for nowhere).
            line.push_str(&record.map(|p| p.display().to_string()).unwrap_or_default());
            line.push('\n');
            pipe.write_all(line.as_bytes())
                .context("cannot tell it what to put back")?;
            // It answers once it holds the way back: a watcher that died
            // on the way must not be taken for one that watches.
            let out = child.stdout.take().context("it has no pipe")?;
            let mut heard = String::new();
            std::io::BufReader::new(out)
                .read_line(&mut heard)
                .context("cannot hear from it")?;
            anyhow::ensure!(heard.trim() == "watching", "it ended before it was ready");
            anyhow::Ok(pipe)
        })();
        match told {
            Ok(pipe) => Ok(Guard {
                child,
                pipe: Some(pipe),
                record: None,
            }),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(e)
            }
        }
    }

    /// Tells the watcher the host put everything back itself.
    pub fn disarm(mut self) {
        if let Some(path) = self.record.take() {
            let _ = std::fs::remove_file(path);
        }
        if let Some(mut pipe) = self.pipe.take() {
            let _ = pipe.write_all(b"done\n");
        }
        let _ = self.child.wait();
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        // Dropped without `disarm`: the pipe closes and the watcher puts
        // the monitors back, which is right when nobody else did.
        self.pipe.take();
        let _ = self.child.wait();
    }
}

/// `pace-host display-guard`: reads what to put back, then waits for the
/// host to say it did so itself, or to go away.
pub fn watch() -> anyhow::Result<()> {
    // Its own session, and deaf to the signals that stop a program, so that
    // what stops the host (a terminal's Ctrl+C, a service manager ending
    // the whole service) does not stop this before it has done its one
    // job. It ends when its pipe says so.
    // SAFETY: setsid has no preconditions, and failing (already a leader)
    // changes nothing; SIG_IGN is a valid disposition for these signals,
    // and no handler runs.
    #[cfg(unix)]
    unsafe {
        libc::setsid();
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::signal(signal, libc::SIG_IGN);
        }
    }
    let stdin = std::io::stdin();
    let lines = stdin.lock().lines();
    watch_on(lines, &mut std::io::stdout())
}

/// The watcher's work, on the lines the host sends and what it answers.
fn watch_on(
    mut lines: impl Iterator<Item = std::io::Result<String>>,
    answer: &mut impl Write,
) -> anyhow::Result<()> {
    let first = lines
        .next()
        .context("the host said nothing")?
        .context("cannot read from the host")?;
    let undo: Undo = serde_json::from_str(&first).context("not something to put back")?;
    let record = lines
        .next()
        .context("the host said nothing of where it wrote it down")?
        .context("cannot read from the host")?;
    let record = (!record.trim().is_empty()).then(|| PathBuf::from(record.trim()));
    writeln!(answer, "watching")?;
    answer.flush()?;
    for line in lines {
        match line {
            Ok(word) if word.trim() == "done" => return Ok(()),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let ran = undo.run_after_host();
    // Put back: nothing is left for the next host to do. Not put back:
    // the record stays, and the next host to start tries again.
    if ran.is_ok()
        && let Some(path) = record
    {
        let _ = std::fs::remove_file(path);
    }
    ran
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pace-guard-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// What puts a desk back, here a file made: `touch` stands in for the
    /// desktop's own command.
    fn undo_making(file: &Path) -> Undo {
        Undo::Commands(vec![vec!["touch".to_owned(), file.display().to_string()]])
    }

    fn lines(text: &str) -> impl Iterator<Item = std::io::Result<String>> + use<> {
        text.lines()
            .map(|l| Ok(l.to_owned()))
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// A host that dies with the screens changed has them put back by its
    /// watcher, which then forgets what it wrote down; a host that put them
    /// back itself and said so leaves the watcher nothing to do.
    #[test]
    fn the_watcher_puts_the_screens_back_only_when_the_host_did_not() {
        let dir = scratch("watcher");
        let (put_back, record) = (dir.join("put-back"), dir.join("record.json"));
        std::fs::write(&record, b"{}").unwrap();
        let undo = serde_json::to_string(&undo_making(&put_back)).unwrap();
        // The pipe closes with no word: the host is gone.
        let mut said = Vec::new();
        watch_on(lines(&format!("{undo}\n{}\n", record.display())), &mut said).unwrap();
        assert_eq!(String::from_utf8(said).unwrap(), "watching\n");
        assert!(put_back.exists(), "the screens were not put back");
        assert!(!record.exists(), "what was written down stayed");
        // The host said it put them back itself.
        let other = dir.join("not-again");
        let undo = serde_json::to_string(&undo_making(&other)).unwrap();
        watch_on(lines(&format!("{undo}\n\ndone\n")), &mut Vec::new()).unwrap();
        assert!(
            !other.exists(),
            "the watcher changed the screens a second time"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A computer that lost power with the screens changed (host and
    /// watcher gone at once) has them put back by the next host to start,
    /// from what was written down, and the record goes.
    #[test]
    fn the_next_host_puts_back_what_a_lost_host_wrote_down() {
        let dir = scratch("replay");
        let put_back = dir.join("put-back");
        let records = dir.join("screens-undo");
        let path = record_in(&records, &undo_making(&put_back)).expect("written down");
        assert!(path.exists());
        replay_in(&records);
        assert!(put_back.exists(), "the screens were not put back");
        assert!(!path.exists(), "the record stayed after it was used");
        // What cannot be put back yet stays for the next start.
        let failing = Undo::Commands(vec![vec!["false".to_owned()]]);
        let kept = record_in(&records, &failing).expect("written down");
        replay_in(&records);
        assert!(kept.exists(), "a way back that failed was forgotten");
        let _ = std::fs::remove_dir_all(dir);
    }
}
