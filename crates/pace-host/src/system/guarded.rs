//! A graphics driver kept on a thread of its own, so that a call it never
//! returns from costs a deadline and not the session.
//!
//! A GPU short of memory need not fail: NVIDIA's driver, refused a channel
//! for a new context, was seen to sit in a call for half a minute, twice,
//! with a guest waiting on "Connecting…" and the capture making nothing. A
//! call into a driver cannot be cancelled, so it is made on a thread that
//! can be left behind: the caller waits for it until a deadline, and past
//! that the thread is abandoned with what it holds (the context, and every
//! buffer and file handed to it), and the caller goes on without the GPU.
//! Whatever is handed over is moved, never lent, so nothing the thread may
//! still touch is freed under it.
//!
//! While a thread left behind on a card is still in its call, that card's
//! driver is not opened again: the next session goes without it at once,
//! rather than leave another thread behind.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

/// What runs on the driver's thread: a question asked of it, answered.
pub trait Serve: Sized + 'static {
    type Ask: Send + 'static;
    type Answer: Send + 'static;
    fn serve(&mut self, ask: Self::Ask) -> Self::Answer;
}

/// The driver did not answer in time: it is left behind.
#[derive(Debug)]
pub struct Stalled {
    /// What it was asked: "opening the GPU", "drawing the screen".
    pub what: &'static str,
    pub waited: Duration,
    /// It was asked earlier, and is still in that call.
    pub earlier: bool,
}

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.earlier {
            write!(
                f,
                "the graphics driver has not finished {} it was asked {:.0} s ago",
                self.what,
                self.waited.as_secs_f64()
            )?;
        } else {
            write!(
                f,
                "the graphics driver did not finish {} in {:.0} s",
                self.what,
                self.waited.as_secs_f64()
            )?;
        }
        if let Some(full) = crate::vram::nearly_full() {
            write!(f, ": {full}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Stalled {}

/// A thread left behind in a call: on which card, since when, at what,
/// and whether it is still in it.
struct Behind {
    card: String,
    since: Instant,
    what: &'static str,
    busy: Arc<AtomicBool>,
}

static BEHIND: Mutex<Vec<Behind>> = Mutex::new(Vec::new());

fn behind() -> std::sync::MutexGuard<'static, Vec<Behind>> {
    BEHIND.lock().unwrap_or_else(|e| e.into_inner())
}

/// A driver on its own thread. Dropped, it lets the thread end once its
/// call returns; it never waits for that.
pub struct Guarded<T: Serve> {
    card: String,
    asks: Option<SyncSender<T::Ask>>,
    answers: Option<Receiver<T::Answer>>,
    /// Set while the thread is in a call into the driver.
    busy: Arc<AtomicBool>,
}

impl<T: Serve> Guarded<T> {
    /// Starts `open` on a thread named `name` and waits for it until
    /// `within`. `open` makes the driver of `card` there, where it stays.
    pub fn open(
        name: &str,
        card: &str,
        what: &'static str,
        within: Duration,
        open: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<Self> {
        {
            let mut behind = behind();
            behind.retain(|b| b.busy.load(Ordering::Acquire));
            if let Some(b) = behind.iter().find(|b| b.card == card) {
                return Err(anyhow::Error::new(Stalled {
                    what: b.what,
                    waited: b.since.elapsed(),
                    earlier: true,
                }));
            }
        }
        let busy = Arc::new(AtomicBool::new(true));
        let (opened_tx, opened) = sync_channel::<anyhow::Result<()>>(1);
        let (asks, asked) = sync_channel::<T::Ask>(1);
        let (answer, answers) = sync_channel::<T::Answer>(1);
        let calling = busy.clone();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let opened = open();
                calling.store(false, Ordering::Release);
                let mut driver = match opened {
                    Ok(driver) => driver,
                    Err(e) => {
                        let _ = opened_tx.send(Err(e));
                        return;
                    }
                };
                // Ends when the caller lets go, or stopped waiting; the
                // driver is closed here, on its own thread.
                if opened_tx.send(Ok(())).is_ok() {
                    while let Ok(ask) = asked.recv() {
                        calling.store(true, Ordering::Release);
                        let answered = driver.serve(ask);
                        calling.store(false, Ordering::Release);
                        if answer.send(answered).is_err() {
                            break;
                        }
                    }
                }
            })?;
        let mut guarded = Self {
            card: card.to_owned(),
            asks: Some(asks),
            answers: None,
            busy,
        };
        match opened.recv_timeout(within) {
            Ok(Ok(())) => {
                guarded.answers = Some(answers);
                Ok(guarded)
            }
            Ok(Err(e)) => Err(e),
            Err(RecvTimeoutError::Timeout) => Err(guarded.leave(what, within)),
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("the graphics driver's thread ended while {what}")
            }
        }
    }

    /// Stops waiting for the thread: it is noted as left behind until its
    /// call returns, and the reason is returned.
    fn leave(&mut self, what: &'static str, waited: Duration) -> anyhow::Error {
        self.asks = None;
        self.answers = None;
        behind().push(Behind {
            card: self.card.clone(),
            since: Instant::now() - waited,
            what,
            busy: self.busy.clone(),
        });
        anyhow::Error::new(Stalled {
            what,
            waited,
            earlier: false,
        })
    }

    /// Asks the driver, waiting until `within` for the answer.
    pub fn ask(
        &mut self,
        ask: T::Ask,
        what: &'static str,
        within: Duration,
    ) -> anyhow::Result<T::Answer> {
        let (Some(asks), Some(answers)) = (&self.asks, &self.answers) else {
            anyhow::bail!("the graphics driver stopped answering earlier");
        };
        if asks.send(ask).is_err() {
            anyhow::bail!("the graphics driver's thread ended");
        }
        match answers.recv_timeout(within) {
            Ok(answer) => Ok(answer),
            Err(RecvTimeoutError::Timeout) => Err(self.leave(what, within)),
            Err(RecvTimeoutError::Disconnected) => {
                anyhow::bail!("the graphics driver's thread ended while {what}")
            }
        }
    }
}

/// `PACE_TEST_GPU`, for proving what happens when a GPU will not do its
/// part, on a computer whose own GPU must not be pushed out of memory:
/// `stall` makes opening the console's graphics driver wait forever (as
/// NVIDIA's did when short of memory), `fail` makes it fail at once as
/// out of memory. Either way the real GPU is never touched, and the GPU
/// is tried even where it would not be (a virtual machine's display), so
/// the fallback can be run anywhere (docs/linux.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Stall,
    Fail,
}

pub fn test_fault() -> Option<Fault> {
    static FAULT: std::sync::OnceLock<Option<Fault>> = std::sync::OnceLock::new();
    *FAULT.get_or_init(|| match std::env::var("PACE_TEST_GPU").ok()?.as_str() {
        "stall" => Some(Fault::Stall),
        "fail" => Some(Fault::Fail),
        _ => None,
    })
}

/// What `PACE_TEST_GPU` does in place of opening the driver: waits
/// forever, or fails as a GPU out of memory would. `Ok` without it.
pub fn test_call() -> anyhow::Result<()> {
    match test_fault() {
        None => Ok(()),
        Some(Fault::Stall) => loop {
            std::thread::sleep(Duration::from_secs(3600));
        },
        Some(Fault::Fail) => {
            anyhow::bail!("the graphics card is out of memory (PACE_TEST_GPU=fail)")
        }
    }
}
