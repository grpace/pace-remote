//! Log lines from the threads that must not wait for whatever the log
//! is written to.
//!
//! A program's log goes to its standard error or to a file, and writing
//! a line waits for that: a terminal that was paused, a pipe nobody is
//! reading, a disk. A line written from a thread its sessions'
//! connections run on ([`crate::QuicThread`]) would hold up every one
//! of them for as long. So those threads leave their lines in a queue
//! that a thread of the log's own writes out, and when the queue is full
//! the line is dropped and counted, never waited for. Every other
//! thread writes its lines itself, as before: what a program says just
//! before it exits is written by the time it does.

use std::{
    cell::Cell,
    io,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

/// Lines that wait to be written, at most.
const WAITING: usize = 4096;

thread_local! {
    static QUEUES: Cell<bool> = const { Cell::new(false) };
}

/// Lines logged on this thread from now on are queued, not written
/// here. Called on each thread a session's connection runs on.
pub(crate) fn queue_on_this_thread() {
    QUEUES.set(true);
}

/// Writes one line.
type Out = Arc<dyn Fn(&[u8]) + Send + Sync>;

enum Said {
    Line(Vec<u8>),
    /// Answered once everything before it is written.
    Flush(mpsc::Sender<()>),
}

/// Where a program's log lines go: give [`Lines::clone`] to the logger
/// as its writer. Each `write` is one whole line.
#[derive(Clone)]
pub struct Lines {
    out: Out,
    queue: mpsc::SyncSender<Said>,
    dropped: Arc<AtomicU64>,
}

/// Writes out what is still queued when dropped, at the end of `main`.
pub struct Flush(mpsc::SyncSender<Said>);

/// Log lines written by `out`, which is called with one line at a time,
/// from the thread that logged it or from the log's own.
pub fn lines(out: impl Fn(&[u8]) + Send + Sync + 'static) -> (Lines, Flush) {
    let out: Out = Arc::new(out);
    let (queue, said) = mpsc::sync_channel::<Said>(WAITING);
    let dropped = Arc::new(AtomicU64::new(0));
    let started = std::thread::Builder::new().name("pace-log".into()).spawn({
        let (out, dropped) = (out.clone(), dropped.clone());
        move || {
            for said in said {
                match said {
                    Said::Line(line) => {
                        out(&line);
                        let lost = dropped.swap(0, Ordering::Relaxed);
                        if lost > 0 {
                            out(format!(
                                "{lost} log lines before this one were not written: the log \
                                 could not keep up\n"
                            )
                            .as_bytes());
                        }
                    }
                    Said::Flush(done) => {
                        let _ = done.send(());
                    }
                }
            }
        }
    });
    // With no thread to write them the queue's far end is gone, and
    // every line is written where it is logged (`write`).
    drop(started);
    (
        Lines {
            out,
            queue: queue.clone(),
            dropped,
        },
        Flush(queue),
    )
}

impl io::Write for Lines {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        if QUEUES.get() {
            match self.queue.try_send(Said::Line(line.to_vec())) {
                Ok(()) => {}
                Err(mpsc::TrySendError::Full(_)) => {
                    self.dropped.fetch_add(1, Ordering::Relaxed);
                }
                Err(mpsc::TrySendError::Disconnected(_)) => (self.out)(line),
            }
        } else {
            (self.out)(line);
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for Flush {
    fn drop(&mut self) {
        let (done, written) = mpsc::channel();
        if self.0.try_send(Said::Flush(done)).is_ok() {
            let _ = written.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// [`lines`] to this program's standard error.
pub fn to_stderr() -> (Lines, Flush) {
    lines(|line| {
        use io::Write;
        let _ = io::stderr().write_all(line);
    })
}

/// Tells `tell` of every panic, on any thread, as one line (the thread,
/// where, and what it said), before Rust's own report to standard error:
/// nobody reads that for an app started from a menu, on a phone, or in a
/// service, and a panic must not pass unseen.
pub fn tell_panics(tell: impl Fn(&str) + Send + Sync + 'static) {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let what = info.payload_as_str().unwrap_or("no message");
        let line = match info.location() {
            Some(at) => format!(
                "a bug stopped thread '{}' at {at}: {what}",
                thread.name().unwrap_or("unnamed")
            ),
            None => format!(
                "a bug stopped thread '{}': {what}",
                thread.name().unwrap_or("unnamed")
            ),
        };
        tell(&line);
        report(info);
    }));
}
