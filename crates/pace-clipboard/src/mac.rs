//! A claim on the Mac's pasteboard, held by a small process of its own.
//!
//! AppKit asks for promised data on a program's main thread and nowhere
//! else (measured: a promise written from another thread is not served
//! until the main run loop turns). In a viewer that thread is the window's,
//! so waiting there for the network would stop the picture. So the program
//! starts itself again as a *keeper*, whose main thread only serves the
//! promise and asks its parent for the bytes over a pipe.
//!
//! Each program calls [`keeper_if_asked`] first thing in `main`.
//!
//! `PACE_PASTEBOARD`, honored only under `PACE_STANDIN_ONLY`, names a
//! pasteboard to use instead of the general one, so a test never touches
//! the person's clipboard.

use crate::{Board, Promised};
use anyhow::Context;
use pace_protocol::share::{Clip, ClipKind};
use std::{
    ffi::CString,
    io::{Read, Write},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc,
    },
    time::Duration,
};

const FLAG: &str = "--pasteboard-keeper";

/// How long a paste is held waiting for the content.
const PASTE_LIMIT: Duration = Duration::from_secs(25);

unsafe extern "C" {
    fn pace_keeper_open(
        name: *const std::ffi::c_char,
        want: unsafe extern "C" fn(i32, *mut *const u8, *mut usize) -> i32,
    );
    fn pace_keeper_count() -> std::ffi::c_long;
    fn pace_keeper_claim(text: i32, png: i32, done: extern "C" fn(std::ffi::c_long));
    fn pace_keeper_release(count: std::ffi::c_long);
    fn pace_keeper_run();
    fn pace_named_read(name: *const std::ffi::c_char, kind: i32, len: *mut usize) -> *mut u8;
    fn pace_named_free(bytes: *mut u8);
    fn pace_named_write(
        name: *const std::ffi::c_char,
        text: *const u8,
        text_len: usize,
        png: *const u8,
        png_len: usize,
    ) -> i32;
}

/// The named pasteboard a test asked for.
fn test_board() -> Option<String> {
    std::env::var_os("PACE_STANDIN_ONLY")?;
    std::env::var("PACE_PASTEBOARD").ok()
}

/// Becomes the keeper if this process was started as one, and never
/// returns then.
pub fn keeper_if_asked() {
    if std::env::args_os().nth(1).is_some_and(|a| a == FLAG) {
        keeper();
    }
}

static ANSWERS: OnceLock<Mutex<mpsc::Receiver<Option<Vec<u8>>>>> = OnceLock::new();
static HELD: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static OUT: Mutex<()> = Mutex::new(());
static CLAIMED: AtomicI64 = AtomicI64::new(-1);

fn say(bytes: &[u8]) {
    let _held = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = std::io::stdout().lock();
    if out.write_all(bytes).and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

/// AppKit, on the main thread, wants one kind of the promise.
unsafe extern "C" fn want(kind: i32, data: *mut *const u8, len: *mut usize) -> i32 {
    let Some(answers) = ANSWERS.get() else {
        return 0;
    };
    let answers = answers.lock().unwrap_or_else(|e| e.into_inner());
    while answers.try_recv().is_ok() {} // an answer to a paste given up on
    say(&[b'W', kind as u8]);
    let Ok(Some(bytes)) = answers.recv_timeout(PASTE_LIMIT) else {
        return 0;
    };
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    *held = bytes;
    // SAFETY: AppKit's shim passes two writable pointers; the bytes stay
    // in `HELD` until the next call, on this same thread.
    unsafe {
        *data = held.as_ptr();
        *len = held.len();
    }
    1
}

extern "C" fn claimed(count: std::ffi::c_long) {
    CLAIMED.store(count, Ordering::Relaxed);
    let mut said = vec![b'K'];
    said.extend_from_slice(&count.to_le_bytes());
    say(&said);
}

fn keeper() -> ! {
    let name = test_board().and_then(|n| CString::new(n).ok());
    let (tx, answers) = mpsc::channel();
    let _ = ANSWERS.set(Mutex::new(answers));
    // SAFETY: the name outlives the call, which copies it; `want` lives
    // as long as the program.
    unsafe { pace_keeper_open(name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()), want) };
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut op = [0u8; 2];
        while input.read_exact(&mut op).is_ok() {
            match op[0] {
                // SAFETY: `claimed` lives as long as the program.
                b'C' => unsafe {
                    pace_keeper_claim((op[1] & 1) as i32, (op[1] >> 1 & 1) as i32, claimed);
                },
                b'R' => {
                    let count = CLAIMED.swap(-1, Ordering::Relaxed);
                    if count >= 0 {
                        // SAFETY: no pointers.
                        unsafe { pace_keeper_release(count) };
                    }
                }
                b'D' => {
                    let mut size = [0u8; 8];
                    if input.read_exact(&mut size).is_err() {
                        break;
                    }
                    let size = u64::from_le_bytes(size);
                    let answer = if size == u64::MAX {
                        None
                    } else {
                        let mut bytes = vec![0u8; size as usize];
                        if input.read_exact(&mut bytes).is_err() {
                            break;
                        }
                        Some(bytes)
                    };
                    let _ = tx.send(answer);
                }
                _ => break,
            }
        }
        // The program that started this is gone, and what it promised.
        let count = CLAIMED.load(Ordering::Relaxed);
        if count >= 0 {
            // SAFETY: no pointers.
            unsafe { pace_keeper_release(count) };
            std::thread::sleep(Duration::from_millis(200));
        }
        std::process::exit(0);
    });
    std::thread::spawn(|| {
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let claimed = CLAIMED.load(Ordering::Relaxed);
            // SAFETY: no pointers.
            if claimed >= 0 && unsafe { pace_keeper_count() } != claimed {
                CLAIMED.store(-1, Ordering::Relaxed);
                say(b"L\0");
            }
        }
    });
    // SAFETY: on the main thread, where the keeper started.
    unsafe { pace_keeper_run() };
    std::process::exit(0);
}

/// The parent's end of a keeper.
pub struct Keeper {
    child: Child,
    input: Arc<Mutex<ChildStdin>>,
    claim: Arc<Mutex<Option<Arc<Promised>>>>,
    counts: mpsc::Receiver<i64>,
    holding: Arc<AtomicBool>,
}

impl Keeper {
    pub fn start() -> anyhow::Result<Self> {
        let exe = std::env::current_exe().context("cannot find this program")?;
        let mut child = Command::new(exe)
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("cannot start the pasteboard's keeper")?;
        let input = Arc::new(Mutex::new(child.stdin.take().context("no pipe")?));
        let mut output = child.stdout.take().context("no pipe")?;
        let claim: Arc<Mutex<Option<Arc<Promised>>>> = Arc::default();
        let holding = Arc::new(AtomicBool::new(false));
        let (count_tx, counts) = mpsc::channel();
        {
            let (input, claim, holding) = (input.clone(), claim.clone(), holding.clone());
            std::thread::Builder::new()
                .name("pasteboard-keeper".into())
                .spawn(move || {
                    let mut op = [0u8; 2];
                    while output.read_exact(&mut op[..1]).is_ok() {
                        match op[0] {
                            b'K' => {
                                let mut count = [0u8; 8];
                                if output.read_exact(&mut count).is_err() {
                                    break;
                                }
                                let _ = count_tx.send(i64::from_le_bytes(count));
                            }
                            b'L' => {
                                let _ = output.read_exact(&mut op[1..]);
                                holding.store(false, Ordering::Relaxed);
                                *claim.lock().unwrap_or_else(|e| e.into_inner()) = None;
                            }
                            b'W' => {
                                if output.read_exact(&mut op[1..]).is_err() {
                                    break;
                                }
                                let kind = if op[1] == 0 {
                                    ClipKind::Text
                                } else {
                                    ClipKind::Png
                                };
                                let promised =
                                    claim.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let input = input.clone();
                                // Off this thread: the keeper's other
                                // messages are read meanwhile.
                                std::thread::spawn(move || {
                                    let bytes = promised.and_then(|p| p.get(kind).ok());
                                    let mut input = input.lock().unwrap_or_else(|e| e.into_inner());
                                    let _ = match bytes {
                                        Some(bytes) => input
                                            .write_all(b"D\0")
                                            .and_then(|()| {
                                                input.write_all(&(bytes.len() as u64).to_le_bytes())
                                            })
                                            .and_then(|()| input.write_all(&bytes)),
                                        None => input.write_all(b"D\0").and_then(|()| {
                                            input.write_all(&u64::MAX.to_le_bytes())
                                        }),
                                    };
                                    let _ = input.flush();
                                });
                            }
                            _ => break,
                        }
                    }
                    holding.store(false, Ordering::Relaxed);
                })
                .context("cannot start the pasteboard's keeper")?;
        }
        Ok(Self {
            child,
            input,
            claim,
            counts,
            holding,
        })
    }

    fn send(&self, op: &[u8]) -> anyhow::Result<()> {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.write_all(op)?;
        input.flush()?;
        Ok(())
    }

    /// Claims the pasteboard. Returns its change count, which is this
    /// program's own and not a copy to report.
    pub fn claim(&self, promised: Arc<Promised>) -> anyhow::Result<i64> {
        while self.counts.try_recv().is_ok() {}
        let flags =
            u8::from(promised.has(ClipKind::Text)) | u8::from(promised.has(ClipKind::Png)) << 1;
        *self.claim.lock().unwrap_or_else(|e| e.into_inner()) = Some(promised);
        self.holding.store(true, Ordering::Relaxed);
        self.send(&[b'C', flags])?;
        let count = self
            .counts
            .recv_timeout(Duration::from_secs(3))
            .context("the pasteboard's keeper did not answer")?;
        anyhow::ensure!(count >= 0, "macOS would not take the claim");
        Ok(count)
    }

    pub fn holds(&self, promised: &Arc<Promised>) -> bool {
        self.holding.load(Ordering::Relaxed)
            && self
                .claim
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, promised))
    }

    pub fn release(&self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        if self.holds(promised) {
            self.holding.store(false, Ordering::Relaxed);
            *self.claim.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.send(b"R\0")?;
        }
        Ok(())
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        // Closing its input ends it; it lets go of a claim on the way.
        drop(self.send(b"X\0"));
        let child = &mut self.child;
        for _ in 0..20 {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// A claim-only board for a viewer. Reading and writing whole content
/// stays with SDL or `arboard`.
#[derive(Default)]
pub struct ClaimBoard(Option<Keeper>);

impl ClaimBoard {
    /// The keeper starts with the first claim: most sessions make none.
    pub fn open() -> anyhow::Result<Self> {
        Ok(Self::default())
    }
}

impl Board for ClaimBoard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        std::thread::sleep(timeout);
        Ok(false)
    }

    fn read(&mut self) -> anyhow::Result<Clip> {
        anyhow::bail!("this board only holds claims")
    }

    fn set(&mut self, _: Clip) -> anyhow::Result<()> {
        anyhow::bail!("this board only holds claims")
    }

    fn claim(&mut self, promised: Arc<Promised>) -> anyhow::Result<()> {
        if self.0.is_none() {
            self.0 = Some(Keeper::start()?);
        }
        self.0
            .as_ref()
            .expect("made above")
            .claim(promised)
            .map(|_| ())
    }

    fn holds(&self, promised: &Arc<Promised>) -> bool {
        self.0.as_ref().is_some_and(|k| k.holds(promised))
    }

    fn release(&mut self, promised: &Arc<Promised>) -> anyhow::Result<()> {
        self.0.as_ref().map_or(Ok(()), |k| k.release(promised))
    }
}

/// The named pasteboard a test gave (`PACE_PASTEBOARD`, under
/// `PACE_STANDIN_ONLY`), read and written whole in place of the general
/// one, so a test of the desktop app's clipboard never touches the
/// person's. Text and PNG only.
pub struct TestPasteboard(CString);

impl TestPasteboard {
    /// `None` unless a test named one.
    pub fn open() -> Option<Self> {
        CString::new(test_board()?).ok().map(Self)
    }

    /// What it holds, in the kinds that travel.
    pub fn read(&self) -> Clip {
        let get = |kind: i32| {
            let mut len = 0usize;
            // SAFETY: a valid C string and a place for the length; the
            // shim returns a malloc'd copy of `len` bytes or NULL.
            let bytes = unsafe { pace_named_read(self.0.as_ptr(), kind, &mut len) };
            if bytes.is_null() {
                return None;
            }
            // SAFETY: as above, `len` bytes from the shim, freed once here.
            let out = unsafe { std::slice::from_raw_parts(bytes, len) }.to_vec();
            // SAFETY: the pointer the shim gave, not used after.
            unsafe { pace_named_free(bytes) };
            Some(out)
        };
        Clip {
            text: get(0).map(|b| String::from_utf8_lossy(&b).into_owned()),
            png: get(1),
            withheld: None,
        }
    }

    /// Replaces what it holds with `clip`; empty clears it.
    pub fn set(&self, clip: &Clip) -> anyhow::Result<()> {
        let text = clip.text.as_deref().map(str::as_bytes);
        let png = clip.png.as_deref();
        // SAFETY: a valid C string and two optional slices, each pointer
        // with its own length; the shim copies them before returning.
        let wrote = unsafe {
            pace_named_write(
                self.0.as_ptr(),
                text.map_or(std::ptr::null(), <[u8]>::as_ptr),
                text.map_or(0, <[u8]>::len),
                png.map_or(std::ptr::null(), <[u8]>::as_ptr),
                png.map_or(0, <[u8]>::len),
            )
        };
        anyhow::ensure!(wrote != 0, "the test pasteboard was not written");
        Ok(())
    }
}
