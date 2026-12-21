//! Encoders opened beside the one in use, so the stream never waits for
//! one.
//!
//! Opening an encoder takes a GPU 200 ms and more, and a decoder that has
//! to start afresh tens of milliseconds. A change of format, codec, profile
//! or size that does not come from the screen itself is therefore prepared
//! while the stream goes on as it is:
//!
//! 1. The new encoder is opened and tried on a thread of its own, the
//!    **bench** ([`Bench`]).
//! 2. The viewers are told what is coming, with a keyframe of a blank
//!    picture made as the stream to come is (`Control::Upcoming`), and open
//!    a decoder for it beside theirs. Their answers are waited for a moment
//!    ([`WARM_MOST`]), the stream still going on.
//! 3. The capture thread puts the new encoder in the old one's place
//!    between two frames, and the next frame is its keyframe. The old one
//!    closes on the bench.
//!
//! In the Windows service, whose encoders live in the capture's helper, the
//! helper has such a thread of its own and is asked now and then.
//!
//! Where there is no room for a second encoder (a GPU out of sessions or
//! memory), the change is made as it must be when the screen itself changes size:
//! the old encoder goes first, and nothing is sent until the new one is
//! open. A change only for a better picture is then not made at all
//! ([`Look::Refused`]).

use super::*;
use std::sync::mpsc;

/// The longest the viewers' decoders are waited for, from when they were
/// told: a phone's media decoder takes up to a third of a second to start,
/// and the answer crosses the network.
const WARM_MOST: Duration = Duration::from_millis(800);

/// What an encoder is wanted for. One opened for other than what is wanted
/// now is of no use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Want {
    pub(super) format: Format,
    /// H.264 in Constrained Baseline (`EncoderConfig::h264_baseline`);
    /// false for another codec, which has no such thing.
    pub(super) baseline: bool,
    /// The size of what it is handed, and the size it makes.
    pub(super) source: (u32, u32),
    pub(super) size: (u32, u32),
}

impl Want {
    pub(super) fn new(
        format: Format,
        baseline: bool,
        source: (u32, u32),
        size: (u32, u32),
    ) -> Self {
        Self {
            format,
            baseline: baseline && format.codec == Codec::H264,
            source,
            size,
        }
    }
}

/// An encoder ready to take over.
pub(super) struct Prepared {
    pub(super) want: Want,
    pub(super) encoder: Encoder,
    pub(super) pick: Pick,
    /// Which encoder, and what was passed over on the way.
    pub(super) words: String,
    /// A keyframe of a blank picture, as its stream begins.
    start: Vec<u8>,
}

/// What there is for a change that is wanted.
pub(super) enum Look {
    /// It is being prepared: the stream goes on as it is.
    Wait,
    /// Make it now, with this encoder; or with one opened in place, when
    /// none could be opened beside.
    Now(Option<Box<Prepared>>),
    /// None could be opened beside the one in use, and the change is not
    /// worth a stream that stops.
    Refused,
}

enum Stage {
    /// On the bench.
    Opening(mpsc::Receiver<anyhow::Result<Prepared>>),
    /// In the Windows service's helper, and when it was last asked.
    #[cfg(windows)]
    InHelper(Encoder, Pick, Instant),
    /// Open; the viewers were told at this moment, under this number.
    Telling(Box<Prepared>, Instant, u32),
}

/// A change being prepared for one of the two encoders.
#[derive(Default)]
pub(super) struct Coming(Option<(Want, Stage)>);

type Job = Box<dyn FnOnce() + Send>;

/// The thread that opens and closes encoders off the frame path, started
/// with the first. It is done with all of them before it is dropped.
#[derive(Default)]
pub(super) struct Bench(Option<(mpsc::Sender<Job>, std::thread::JoinHandle<()>)>);

impl Bench {
    /// Runs `job` after those before it; gives it back when there is no
    /// thread to run it.
    fn run(&mut self, job: Job) -> Result<(), Job> {
        if self.0.is_none() {
            let (jobs, waiting) = mpsc::channel::<Job>();
            let thread = std::thread::Builder::new()
                .name("encoders".into())
                .spawn(move || {
                    // An encoder on the CPU keeps the priority of the
                    // thread that opened it.
                    pace_network::frame_path::usual();
                    while let Ok(job) = waiting.recv() {
                        job();
                    }
                });
            match thread {
                Ok(thread) => self.0 = Some((jobs, thread)),
                Err(e) => {
                    tracing::warn!("no thread to open encoders on: {e}");
                    return Err(job);
                }
            }
        }
        match &self.0 {
            Some((jobs, _)) => jobs.send(job).map_err(|e| e.0),
            None => Err(job),
        }
    }

    /// Closes an encoder the stream is done with, which takes a GPU tens
    /// of milliseconds. The capture's memory may go the moment this
    /// returns.
    pub(super) fn close(&mut self, mut encoder: Encoder) {
        encoder.unpin();
        encoder.rest();
        if encoder.closes_here() {
            return;
        }
        // With no thread it closes here, as the job is dropped.
        drop(self.run(Box::new(move || drop(encoder))));
    }

    /// Waits until everything given to it is done: an encoder closing
    /// still holds its session and memory.
    pub(super) fn settle(&mut self) {
        let (done, wait) = mpsc::channel::<()>();
        if self.0.is_some() && self.run(Box::new(move || drop(done))).is_ok() {
            let _ = wait.recv();
        }
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if let Some((jobs, thread)) = self.0.take() {
            drop(jobs);
            let _ = thread.join();
        }
    }
}

impl Coming {
    /// Looks how far the change to `want` is for the riders of `rung`, and
    /// starts preparing it, with the encoders `picks` and `config` name,
    /// the first time it is asked. `link` is the capture's. `worth` says
    /// whether the change is made even when the stream has to stop for it.
    pub(super) fn look(
        &mut self,
        bench: &mut Bench,
        picture: &Picture,
        rung: u8,
        want: Want,
        worth: bool,
        open: impl FnOnce() -> Option<Open>,
    ) -> Look {
        if self.0.as_ref().is_some_and(|(at, _)| *at != want) {
            // Something else is wanted by now.
            self.forget(bench);
        }
        let Some((_, stage)) = self.0.as_mut() else {
            let Some(open) = open() else {
                return Look::Now(None);
            };
            #[cfg(windows)]
            if matches!(open.link, encode::Link::Helper(_)) {
                return match open.in_helper(rung) {
                    Ok((encoder, pick)) => {
                        self.0 = Some((want, Stage::InHelper(encoder, pick, Instant::now())));
                        Look::Wait
                    }
                    Err(e) => not_beside(want, worth, &e),
                };
            }
            let (done, opened) = mpsc::channel();
            let job: Job = Box::new(move || {
                // Dropped, and so closed here, when nobody waits for it
                // anymore.
                let _ = done.send(open.prepare(want));
            });
            if bench.run(job).is_err() {
                return Look::Now(None);
            }
            self.0 = Some((want, Stage::Opening(opened)));
            return Look::Wait;
        };
        match stage {
            Stage::Opening(opened) => {
                let prepared = match opened.try_recv() {
                    Err(mpsc::TryRecvError::Empty) => return Look::Wait,
                    Ok(prepared) => prepared,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        Err(anyhow!("opening it failed on its thread"))
                    }
                };
                self.tell(picture, rung, want, worth, prepared)
            }
            #[cfg(windows)]
            Stage::InHelper(_, _, asked) if asked.elapsed() < ASK_HELPER => Look::Wait,
            #[cfg(windows)]
            Stage::InHelper(encoder, _, asked) => {
                *asked = Instant::now();
                let opened = match encoder {
                    Encoder::Helper(remote) => remote.opened(),
                    _ => Err(anyhow!("it is not in the helper")),
                };
                let opened = match opened {
                    Ok(None) => return Look::Wait,
                    Ok(Some(start)) => Ok(start),
                    Err(e) => Err(e),
                };
                let Some((_, Stage::InHelper(encoder, pick, _))) = self.0.take() else {
                    return Look::Wait;
                };
                let prepared = opened.map(|start| Prepared {
                    want,
                    words: format!("encoding {} with {}", want.format, pick.name()),
                    encoder,
                    pick,
                    start,
                });
                self.tell(picture, rung, want, worth, prepared)
            }
            Stage::Telling(_, since, id) => {
                let waited = since.elapsed();
                if waited < WARM_MOST && !picture.all_warm(rung, *id) {
                    return Look::Wait;
                }
                tracing::debug!(
                    "the viewers' decoders were waited for {} ms",
                    waited.as_millis()
                );
                Look::Now(self.take(want))
            }
        }
    }

    /// The encoder is open, or would not: its viewers are told.
    fn tell(
        &mut self,
        picture: &Picture,
        rung: u8,
        want: Want,
        worth: bool,
        prepared: anyhow::Result<Prepared>,
    ) -> Look {
        match prepared {
            Ok(mut prepared) => {
                let start = std::mem::take(&mut prepared.start);
                let id = picture.tell_upcoming(rung, want.format, want.size, start);
                self.0 = Some((want, Stage::Telling(Box::new(prepared), Instant::now(), id)));
                Look::Wait
            }
            Err(e) => {
                self.0 = None;
                not_beside(want, worth, &e)
            }
        }
    }

    /// The encoder prepared for `want`, if it is ready.
    pub(super) fn take(&mut self, want: Want) -> Option<Box<Prepared>> {
        match self.0.take() {
            Some((at, Stage::Telling(prepared, ..))) if at == want => Some(prepared),
            other => {
                self.0 = other;
                None
            }
        }
    }

    /// Keeps an encoder that is ready for the turn it is taken in.
    pub(super) fn keep(&mut self, prepared: Box<Prepared>) {
        self.0 = Some((prepared.want, Stage::Telling(prepared, Instant::now(), 0)));
    }

    /// Whether a change is being prepared.
    pub(super) fn any(&self) -> bool {
        self.0.is_some()
    }

    /// What was being prepared is of no use anymore.
    pub(super) fn forget(&mut self, bench: &mut Bench) {
        if let Some((_, Stage::Telling(prepared, ..))) = self.0.take() {
            bench.close(prepared.encoder);
        }
    }
}

/// How often the helper is asked whether its encoder is open.
#[cfg(windows)]
const ASK_HELPER: Duration = Duration::from_millis(10);

/// What becomes of a change no encoder could be opened beside for.
fn not_beside(want: Want, worth: bool, e: &anyhow::Error) -> Look {
    tracing::info!(
        "no encoder for {} at {}x{} opened beside the one in use ({e:#}): {}",
        want.format,
        want.size.0,
        want.size.1,
        if worth {
            "it is opened in its place"
        } else {
            "the stream stays as it is"
        }
    );
    if worth {
        Look::Now(None)
    } else {
        Look::Refused
    }
}

/// How an encoder is to be opened beside another.
pub(super) struct Open {
    /// The encoders to try, best first.
    pub(super) picks: Vec<Pick>,
    /// The owner named the encoder: nothing is passed over for having
    /// failed before.
    pub(super) explicit: bool,
    pub(super) config: EncoderConfig,
    /// The capture's, as `encode::Link::beside` makes it, or the Windows
    /// service's helper, which opens it itself.
    pub(super) link: encode::Link,
}

impl Open {
    /// Opens and tries the encoder, and makes the blank keyframe. On the
    /// bench.
    fn prepare(self, want: Want) -> anyhow::Result<Prepared> {
        let started = Instant::now();
        let opened = encode::ahead(&self.picks, self.explicit, self.config, &self.link)?;
        tracing::debug!(
            "opened an encoder for {} at {}x{} beside the one in use, and a blank keyframe of {} \
             bytes, in {} ms",
            want.format,
            want.size.0,
            want.size.1,
            opened.start.len(),
            started.elapsed().as_millis()
        );
        Ok(Prepared {
            want,
            encoder: opened.encoder,
            pick: opened.pick,
            words: opened.report.line(),
            start: opened.start,
        })
    }

    /// Has the Windows service's helper open it, which is then asked now
    /// and then whether it has.
    #[cfg(windows)]
    fn in_helper(self, rung: u8) -> anyhow::Result<(Encoder, Pick)> {
        use crate::windows::remote::RemoteEncoder;
        let encode::Link::Helper(link) = &self.link else {
            bail!("the capture is in this process");
        };
        let pick = self.picks.into_iter().next().context("no encoder to try")?;
        let encoder = RemoteEncoder::open_beside(link, rung == LOW, &pick, self.config)?;
        Ok((Encoder::Helper(Box::new(encoder)), pick))
    }
}
