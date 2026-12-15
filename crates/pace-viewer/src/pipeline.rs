//! From the session to decoded pictures: the session's frame thread calls
//! [`Decoding`] with each frame, which decodes it and hands the picture to
//! whoever draws.
//!
//! The decoder is opened and tried before the session connects
//! ([`Decoders::probe`]): opening a GPU decoder can take a few hundred
//! milliseconds, and the host starts sending the moment it has said
//! hello. A host that comes back sending another codec gets a decoder for
//! it on the same device, or in software.
//!
//! A GPU decoder still starts its decoding session at the stream's first
//! keyframe, since the session is made for the stream's own parameters:
//! 15 to 17 ms with Vulkan Video and 55 with NVDEC at 1024x576, against
//! 1 to 2 ms a picture after it. So the first pictures of a stream of
//! ordinary size are decoded in software meanwhile, and the GPU decoder
//! is handed the same frames on a thread of its own (`Warming`); it
//! takes over at the first frame after it has caught up.
//!
//! A change the host says is coming (`Control::Upcoming`) costs neither: a
//! GPU decoder of its own starts on a blank keyframe of the stream to come
//! ([`OpenedAhead`]), on such a thread, while the one in use goes on, and takes
//! over at the keyframe the change is made at.
//!
//! Opening the GPU's device is most of the probe (290 to 420 ms for
//! Vulkan Video), and a host that is already running answers sooner than
//! that. So what a probe found is kept between runs ([`probe_ahead`]): the
//! next run offers the host the same at once and probes beside the
//! connection, and a stream that starts before the probe is done is
//! decoded in software until the GPU decoder has caught up with it.

use crate::decode::{self, Backend, CodecWanted, Decoder, Decoders, Found, Picture, PresentDevice};
use pace_client::{FrameSink, Taken, UpcomingReady};
use pace_network::lock::Locked;
use pace_protocol::{
    control::{Chroma, Codec, Upcoming},
    video::{Frame, FrameMeta},
};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The most a stream is kept for a GPU decoder still being found: frames
/// since the last keyframe, and their bytes. Past either the session goes
/// on in software.
const LATE_MOST_FRAMES: usize = 900;
const LATE_MOST_BYTES: usize = 64 << 20;

/// The longest a session that ends waits for a GPU decoder still being
/// found, so it closes before the program exits.
const PROBE_GONE: Duration = Duration::from_secs(3);

/// What a `hello` says of this device's decoders.
#[derive(Debug, Clone)]
pub struct Offer {
    /// Codecs decoded in 4:2:0, best first.
    pub codecs: Vec<Codec>,
    /// Those also decoded in 4:4:4.
    pub codecs_444: Vec<Codec>,
    /// Those decoded on a GPU or media engine.
    pub codecs_hw: Vec<Codec>,
    /// The one the person asked for (`Hello::codec_asked`).
    pub codec_asked: Option<Codec>,
    /// `Hello::scaled_hevc`.
    pub scaled_hevc: bool,
    /// `Hello::h264_recovery`.
    pub h264_recovery: bool,
    /// `Hello::h264_baseline`.
    pub h264_baseline: bool,
}

impl Offer {
    fn of(found: &Found) -> Self {
        Self {
            codecs: found.codecs.clone(),
            codecs_444: found.codecs_444.clone(),
            codecs_hw: found.in_hardware(),
            codec_asked: None,
            scaled_hevc: found.shows_scaled_hevc(),
            h264_recovery: found.h264_recovery,
            h264_baseline: found.h264_baseline,
        }
    }
}

/// The decoders a session starts with: tried already, or being tried on a
/// thread of their own while the session connects.
pub enum Probed {
    /// Tried, and open.
    Now(Decoders),
    /// On their way, or why none could be had.
    Later(std::sync::mpsc::Receiver<anyhow::Result<Decoders>>),
}

/// The device the decoders are on, for a window that draws with it: known
/// once they have been tried.
#[derive(Clone, Default)]
pub struct DeviceWait(Arc<(Mutex<Option<Option<PresentDevice>>>, Condvar)>);

impl DeviceWait {
    fn set(&self, device: Option<PresentDevice>) {
        *self.0.0.locked() = Some(device);
        self.0.1.notify_all();
    }

    /// The decoders' hardware device, once they have been tried; `None`
    /// in software, and when none could be had.
    pub fn wait(&self) -> Option<PresentDevice> {
        let mut known = self.0.0.locked();
        loop {
            if let Some(device) = known.as_ref() {
                return device.clone();
            }
            known = self.0.1.wait(known).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// What [`probe_ahead`] hands back.
pub struct Ahead {
    /// What to tell the host.
    pub offer: Offer,
    /// The decoders, for [`Decoding::new`].
    pub probed: Probed,
    /// Their device, for the window.
    pub device: DeviceWait,
}

impl Ahead {
    /// Decoders tried already, as [`probe_ahead`] hands them back.
    pub fn of(decoders: Decoders) -> Self {
        let device = DeviceWait::default();
        device.set(decoders.present_device());
        Self {
            offer: Offer::of(&decoders.found()),
            probed: Probed::Now(decoders),
            device,
        }
    }

    /// The same, asking the host for the codec the person chose.
    pub fn asking(mut self, wanted: CodecWanted) -> Self {
        self.offer.codec_asked = wanted.only();
        self
    }
}

/// What a session's decoder offers a host, without waiting for the GPU's
/// device where the last run already found what decodes here.
///
/// `kept` is the file that remembers it. With `Backend::Auto`, and a file
/// written on this machine as it is now (`decode::machine_key`), the offer
/// is the file's, and the decoders are tried on a thread of their own
/// while the caller connects; the file is written again when they turn
/// out otherwise. Without one, or for a backend named by hand (which must
/// fail before anything else happens), they are tried here first, as
/// [`probe`] does. `wanted` narrows the offer to one codec.
pub fn probe_ahead(
    backend: Backend,
    threads: usize,
    wanted: CodecWanted,
    kept: Option<std::path::PathBuf>,
) -> anyhow::Result<Ahead> {
    let device = DeviceWait::default();
    let key = decode::machine_key(backend, threads).filter(|_| backend == Backend::Auto);
    let kept = kept.zip(key);
    let remembered = kept.as_ref().and_then(|(file, key)| {
        let found = Found::read(file, key)?;
        found.decodes_asked(wanted).ok()?;
        let offered = found.clone();
        Some((found, offered))
    });
    if let Some((found, offered)) = remembered {
        let (file, key) = kept.clone().expect("read from it");
        let (tx, rx) = std::sync::mpsc::channel();
        let slot = device.clone();
        let spawned = std::thread::Builder::new()
            .name("decoder-probe".into())
            .spawn(move || {
                let probed = probe(backend, threads);
                match &probed {
                    Ok(decoders) => {
                        let now = Found {
                            key,
                            ..decoders.found()
                        };
                        if now != found {
                            tracing::info!(
                                "what decodes here changed since the last run; the next one \
                                 offers it"
                            );
                            now.write(&file);
                        }
                    }
                    // Nothing to offer from next time.
                    Err(_) => drop(std::fs::remove_file(&file)),
                }
                let probed = probed.and_then(|decoders| {
                    decoders.decodes_asked(wanted)?;
                    Ok(decoders)
                });
                slot.set(probed.as_ref().ok().and_then(Decoders::present_device));
                let _ = tx.send(probed);
            });
        if spawned.is_ok() {
            tracing::info!(
                "offering what the last run decoded with {:?}: {}",
                offered.backend,
                offered
                    .codecs
                    .iter()
                    .map(|c| c.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            return Ok(Ahead {
                offer: Offer::of(&offered),
                probed: Probed::Later(rx),
                device,
            }
            .asking(wanted));
        }
    }
    let decoders = probe(backend, threads)?;
    if let Some((file, key)) = kept {
        Found {
            key,
            ..decoders.found()
        }
        .write(&file);
    }
    decoders.decodes_asked(wanted)?;
    Ok(Ahead::of(decoders).asking(wanted))
}

/// A session decoding in software while its GPU decoder is still being
/// found: the frames since the last keyframe, for it to catch up on.
struct Late {
    found: std::sync::mpsc::Receiver<anyhow::Result<Decoders>>,
    kept: Vec<Vec<u8>>,
    bytes: usize,
}

/// The largest stream whose first pictures are decoded in software while
/// the GPU decoder starts: a 1080p keyframe takes 4 to 9 ms there, less
/// than the GPU decoder's start; a 4K one takes longer.
const WARM_MOST_PIXELS: u64 = 1920 * 1200;

/// A decoder the stream is done with closes once the new one's first
/// pictures and the presenter's change to them are past, and the stream
/// has held still this long; or after the most, whatever the stream does.
const RETIRE_AFTER: Duration = Duration::from_secs(1);
const STILL_FOR: Duration = Duration::from_millis(250);
const RETIRE_MOST: Duration = Duration::from_secs(30);

/// How long a decoder opened ahead is kept for a change that does not
/// come: the host makes it within a second of saying so.
const AHEAD_MOST: Duration = Duration::from_secs(10);

/// A GPU decoder for a stream the host said is coming.
struct OpenedAhead {
    warming: Warming,
    chroma: Chroma,
    /// The parameter sets that stream's keyframes carry.
    sets: Vec<Vec<u8>>,
    since: Instant,
}

/// A GPU decoder starting on a thread of its own, on a stream's first
/// frames, while the same frames are decoded in software.
struct Warming {
    /// What the GPU decoder is, for the window to present with.
    backend: Backend,
    device: Option<decode::PresentDevice>,
    codec: Codec,
    shared: Arc<WarmShared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[derive(Default)]
struct WarmShared {
    state: Mutex<WarmState>,
    more: Condvar,
}

#[derive(Default)]
struct WarmState {
    /// Frames for the GPU decoder, in order.
    queue: VecDeque<Vec<u8>>,
    /// It has decoded a picture and everything handed to it, or was asked
    /// back: here to be taken.
    ready: Option<Decoder>,
    /// It failed on this stream, and why.
    failed: Option<String>,
    /// Asked back at once, caught up or not.
    back: bool,
}

impl Warming {
    /// Starts `gpu` on a thread of its own, on `first` (the stream so far,
    /// when it has begun without it); when no thread can be had, it comes
    /// back with why.
    /// `ready` is said once it has decoded them, or cannot.
    fn start(
        gpu: Decoder,
        first: Vec<Vec<u8>>,
        ready: Option<UpcomingReady>,
    ) -> Result<Self, Box<(Decoder, std::io::Error)>> {
        let shared = Arc::new(WarmShared::default());
        shared.state.locked().queue.extend(first);
        let (backend, device, codec) = (gpu.backend(), gpu.present_device(), gpu.codec());
        // Taken by the thread as it starts: a thread that cannot be made
        // would otherwise drop it with the closure.
        let handed = Arc::new(Mutex::new(Some(gpu)));
        let thread = {
            let (shared, handed) = (shared.clone(), handed.clone());
            std::thread::Builder::new()
                .name("decode-warming".into())
                .spawn(move || {
                    let gpu = handed.locked().take();
                    if let Some(gpu) = gpu {
                        warm(gpu, &shared);
                    }
                    if let Some(ready) = ready {
                        ready.say();
                    }
                })
        };
        match thread {
            Ok(thread) => Ok(Self {
                backend,
                device,
                codec,
                shared,
                thread: Some(thread),
            }),
            Err(e) => {
                let gpu = handed.locked().take();
                Err(Box::new((gpu.expect("no thread took it"), e)))
            }
        }
    }

    /// Hands it the next frame, unless it is ready to take over (`Ok`) or
    /// failed (`Err`), when that comes back instead and its thread is over.
    fn feed(&mut self, data: &[u8]) -> Option<Result<Decoder, String>> {
        let mut state = self.shared.state.locked();
        let done = match (state.ready.take(), state.failed.take()) {
            (Some(gpu), _) => Some(Ok(gpu)),
            (None, Some(why)) => Some(Err(why)),
            (None, None) => None,
        };
        if done.is_none() {
            // A copy, for a few frames at a stream's start only.
            state.queue.push_back(data.to_vec());
            self.shared.more.notify_one();
            return None;
        }
        drop(state);
        self.join();
        done
    }

    /// The GPU decoder, if it has caught up with all it was handed.
    fn caught_up(&mut self) -> Option<Decoder> {
        let gpu = self.shared.state.locked().ready.take()?;
        self.join();
        Some(gpu)
    }

    /// Asks for the GPU decoder back at once, caught up or not: the stream
    /// ended or the decoder is wanted elsewhere. `None` when it failed.
    fn take_back(mut self) -> Option<Decoder> {
        self.shared.state.locked().back = true;
        self.shared.more.notify_one();
        self.join();
        self.shared.state.locked().ready.take()
    }

    fn join(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Warming {
    /// Its decoder closes on its own thread, before anyone is told the
    /// session let go of its decoders.
    fn drop(&mut self) {
        self.shared.state.locked().back = true;
        self.shared.more.notify_one();
        self.join();
    }
}

/// The GPU decoder's thread: decodes what it is handed, for nobody to see,
/// until it has decoded a picture and has nothing more to do.
fn warm(mut gpu: Decoder, shared: &WarmShared) {
    // Its pictures are dropped: nothing is copied back that nobody shows.
    gpu.keep_on_gpu(true);
    let mut decoded = false;
    loop {
        let data = {
            let mut state = shared.state.locked();
            loop {
                if state.back || (decoded && state.queue.is_empty()) {
                    state.ready = Some(gpu);
                    return;
                }
                if let Some(data) = state.queue.pop_front() {
                    break data;
                }
                state = shared
                    .more
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        match gpu.decode(&data) {
            Ok(Some(_)) => decoded = true,
            Ok(None) => {}
            Err(e) => {
                shared.state.locked().failed = Some(format!("{e:#}"));
                return;
            }
        }
    }
}

/// What the window asks of the decode thread about its decoder. Only
/// Windows asks, where the decoder has to be on the renderer's device for
/// its pictures to stay on the GPU.
pub enum Swap {
    /// Decode with this one, which is on the renderer's own device, from
    /// the next keyframe (which is asked for), and leave its pictures on
    /// the GPU.
    To(Decoder),
    /// The renderer's device is no place for the decoder anymore: decode
    /// on a device of its own again, from the next keyframe.
    Away,
}

/// What the window and the decode thread share about the decoder.
#[derive(Default)]
pub struct Control {
    /// The window draws with the decoder's device and wants pictures left
    /// on the GPU. Read before each frame.
    pub keep_on_gpu: AtomicBool,
    swap: Mutex<Option<Swap>>,
    /// Says to look at `swap`, so no lock is taken for it on an ordinary
    /// frame.
    swap_asked: AtomicBool,
    /// What the host sends, once a connection began, and the device it is
    /// decoded on, for a window to present with.
    started: Mutex<Option<Started>>,
    began: Condvar,
    /// The decoder could not start or go on: why, for the window to say.
    failed: Mutex<Option<String>>,
    /// Where a keyframe is asked for.
    session: Mutex<Weak<pace_client::Session>>,
    /// Testing only (`--simulate-garbled`): scramble every frame before
    /// it is decoded, to show what a viewer says of a stream it cannot
    /// decode.
    pub garble: AtomicBool,
    /// Testing only (`--simulate-stall`): hold the frame thread this many
    /// milliseconds every `STALL_EVERY`, as a decoder that opens or
    /// catches up on a large keyframe does.
    pub stall_ms: AtomicU32,
    /// When the last frame came to the decoder, Unix micros; 0 once the
    /// session is over.
    frame_us: AtomicU64,
    /// The decode thread is done and its decoder closed.
    ended: Mutex<bool>,
    over: Condvar,
    /// The first pictures each stream decoded, for the report.
    first: Mutex<Vec<Vec<FirstDecode>>>,
}

/// One of the first pictures a stream decoded: from its last packet's
/// arrival to decoded and handed on, which is what the start of a GPU
/// decoder lengthens.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct FirstDecode {
    /// From its last packet's arrival to decoded, in milliseconds.
    pub decode_ms: f32,
    /// It was a keyframe.
    pub keyframe: bool,
}

/// How many pictures of each stream are kept in [`Control::first_decodes`].
const FIRST_DECODES: usize = 3;

/// How often `--simulate-stall` holds the frame thread.
const STALL_EVERY: Duration = Duration::from_secs(3);

/// What a connection's stream is, and what decodes it.
#[derive(Clone)]
pub struct Started {
    /// The stream's codec.
    pub codec: Codec,
    /// How much color detail it carries.
    pub chroma: Chroma,
    /// What decodes it.
    pub backend: Backend,
    /// The decoder's hardware device; `None` in software.
    pub device: Option<PresentDevice>,
}

impl Control {
    /// The session whose host is asked for keyframes.
    pub fn set_session(&self, session: &Arc<pace_client::Session>) {
        *self.session.locked() = Arc::downgrade(session);
    }

    /// A frame would not decode: the session says so once none has shown
    /// for a while (`Session::undecodable`).
    /// Whether no frame has come for `long`, or the session is over.
    fn still(&self, long: Duration) -> bool {
        let last = self.frame_us.load(Ordering::Relaxed);
        last == 0 || pace_protocol::now_micros().saturating_sub(last) >= long.as_micros() as u64
    }

    fn say_undecodable(&self, why: String) {
        if let Some(session) = self.session.locked().upgrade() {
            session.decode_failed(why);
        }
    }

    /// Asks the host for a keyframe, so a fresh picture comes at once: on
    /// a still screen the next would otherwise be a long time coming.
    pub fn want_keyframe(&self) {
        if let Some(session) = self.session.locked().upgrade() {
            session.request_keyframe();
        }
    }

    /// Leaves `swap` for the decode thread, which acts on it at its next
    /// frame, and asks the host for a keyframe: the frame both kinds of
    /// swap wait for.
    pub fn ask(&self, swap: Swap) {
        *self.swap.locked() = Some(swap);
        self.swap_asked.store(true, Ordering::Relaxed);
        self.want_keyframe();
    }

    /// What the newest connection sends and what decodes it; `None`
    /// before the first began.
    pub fn started(&self) -> Option<Started> {
        self.started.locked().clone()
    }

    /// Waits until a connection's stream began, at most `wait`.
    pub fn wait_started(&self, wait: Duration) -> Option<Started> {
        let guard = self.started.locked();
        let (guard, _) = self
            .began
            .wait_timeout_while(guard, wait, |s| s.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        guard.clone()
    }

    /// Waits until the session has let go of its decoder, at most `wait`:
    /// a program that exits while a GPU decoder is still closing on
    /// another thread crashes in the driver.
    pub fn wait_ended(&self, wait: Duration) {
        let guard = self.ended.locked();
        let _ = self.over.wait_timeout_while(guard, wait, |ended| !*ended);
    }

    /// Why decoding stopped, once, when it did.
    pub fn take_failure(&self) -> Option<String> {
        self.failed.locked().take()
    }

    /// Each stream's first decoded pictures, in order.
    pub fn first_decodes(&self) -> Vec<Vec<FirstDecode>> {
        self.first.locked().clone()
    }

    fn note_stream(&self) {
        self.first.locked().push(Vec::with_capacity(FIRST_DECODES));
    }

    fn note_decoded(&self, received_us: u64, keyframe: bool) {
        let mut first = self.first.locked();
        if let Some(now) = first.last_mut().filter(|f| f.len() < FIRST_DECODES) {
            now.push(FirstDecode {
                decode_ms: pace_protocol::now_micros().saturating_sub(received_us) as f32 / 1000.0,
                keyframe,
            });
        }
    }
}

/// One decoded picture, on its way to whoever draws.
pub struct Fresh<'a, 'p> {
    /// The picture, borrowed from the decoder until the next one.
    pub picture: &'a mut Picture<'p>,
    /// What the host said of the frame.
    pub meta: FrameMeta,
    /// The frame's size as it arrived.
    pub bytes: usize,
    /// When its last packet arrived, in microseconds
    /// (`pace_protocol::now_micros`).
    pub received_us: u64,
}

/// The session's video, decoded as it comes. `out` takes each picture on
/// the frame thread: it copies or converts what it wants to keep.
pub struct Decoding<F> {
    control: Arc<Control>,
    /// The decoders tried before connecting, or still being tried, until
    /// the host says which.
    probed: Option<Probed>,
    /// A GPU decoder still being found, while software decodes.
    late: Option<Late>,
    decoder: Option<Decoder>,
    /// The chroma sampling `decoder` was last given: a change of it takes a
    /// decoder of its own, as a change of codec does.
    chroma: Option<Chroma>,
    backend: Backend,
    threads: usize,
    /// A decoder the window made on its renderer's device, waiting for the
    /// keyframe it starts at; whether the decoder in use is such a one;
    /// and whether frames are skipped until a keyframe, which a decoder
    /// that has seen nothing needs.
    waiting: Option<Decoder>,
    on_renderer: bool,
    need_key: bool,
    asked_key: Option<Instant>,
    asks: u32,
    decoded_any: bool,
    /// A GPU decoder starting beside the software one in `decoder`.
    warming: Option<Warming>,
    /// One for a change that is coming.
    ahead: Option<OpenedAhead>,
    /// Decoders the stream is done with, closing on threads of their own,
    /// waited for at the end.
    closing: Vec<std::thread::JoinHandle<()>>,
    /// When `--simulate-stall` next holds the frame thread.
    stall_at: Option<Instant>,
    out: F,
    /// Running totals for a once-in-a-while breakdown in the debug log.
    timed: (u32, u64, u64, u64),
}

impl<F: FnMut(Fresh<'_, '_>) + Send + 'static> Decoding<F> {
    /// `backend` is what was asked for (`Auto` lets a device that fails on
    /// the stream's first frames give way to software).
    pub fn new(
        control: Arc<Control>,
        probed: Probed,
        backend: Backend,
        threads: usize,
        out: F,
    ) -> Self {
        Self {
            control,
            probed: Some(probed),
            late: None,
            decoder: None,
            chroma: None,
            backend,
            threads,
            waiting: None,
            on_renderer: false,
            need_key: false,
            asked_key: None,
            asks: 0,
            decoded_any: false,
            warming: None,
            ahead: None,
            closing: Vec::new(),
            stall_at: None,
            out,
            timed: (0, 0, 0, 0),
        }
    }

    fn fail(&mut self, why: String) {
        tracing::warn!("{why}");
        *self.control.failed.locked() = Some(why);
        self.decoder = None;
    }

    fn say_started(&self, chroma: Chroma) {
        // While a GPU decoder starts, it is the one to present with: the
        // software one only bridges its first frames.
        let started = match (&self.warming, &self.decoder) {
            (Some(warming), _) => Started {
                codec: warming.codec,
                chroma,
                backend: warming.backend,
                device: warming.device.clone(),
            },
            (None, Some(decoder)) => Started {
                codec: decoder.codec(),
                chroma,
                backend: decoder.backend(),
                device: decoder.present_device(),
            },
            (None, None) => return,
        };
        *self.control.started.locked() = Some(started);
        self.control.began.notify_all();
    }

    /// The GPU decoder that was starting, back in place now.
    fn end_warming(&mut self) {
        if let Some(warming) = self.warming.take()
            && let Some(gpu) = warming.take_back()
        {
            self.decoder = Some(gpu);
            self.decoded_any = false;
        }
    }

    /// Has a GPU decoder that has decoded nothing of this stream start on
    /// a thread of its own, and decodes in software meanwhile: only where
    /// the choice is this viewer's, for a stream small enough that its
    /// first keyframe decodes sooner in software, and when software
    /// decodes it.
    fn start_warming(&mut self, size: (u32, u32)) {
        let warmable = self.backend == Backend::Auto
            && self.waiting.is_none()
            && !self.on_renderer
            && !self.decoded_any
            && (size.0 as u64 * size.1 as u64) <= WARM_MOST_PIXELS
            && self
                .decoder
                .as_ref()
                .is_some_and(|d| d.backend() != Backend::Software);
        if !warmable {
            return;
        }
        let Some(gpu) = self.decoder.take() else {
            return;
        };
        let software = match Decoder::open(Backend::Software, gpu.codec(), self.threads) {
            Ok(software) => software,
            Err(e) => {
                tracing::debug!("no software decoder to bridge the GPU's start: {e:#}");
                self.decoder = Some(gpu);
                return;
            }
        };
        match Warming::start(gpu, Vec::new(), None) {
            Ok(warming) => {
                self.warming = Some(warming);
                self.decoder = Some(software);
            }
            Err(back) => {
                let (gpu, e) = *back;
                tracing::debug!("the GPU decoder starts on the stream itself: {e:#}");
                self.decoder = Some(gpu);
            }
        }
    }
}

/// The chroma a stream was last said to have; 4:2:0 before any was.
fn chroma_of(chroma: Option<Chroma>) -> Chroma {
    chroma.unwrap_or(Chroma::Yuv420)
}

impl<F: FnMut(Fresh<'_, '_>) + Send + 'static> Decoding<F> {
    /// Looks whether the GPU decoder has been found, before `frame` is
    /// decoded. Not yet: the frame is kept, with those since the last
    /// keyframe. Found: it starts on a thread of its own with what was
    /// kept (`Warming`), `frame` not among it, and takes over once it has
    /// caught up. A stream it would have to be kept too long for goes on
    /// in software.
    fn tend_late(&mut self, frame: &Frame, chroma: Chroma) {
        let Some(late) = self.late.as_mut() else {
            return;
        };
        let found = match late.found.try_recv() {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if frame.meta.keyframe {
                    late.kept.clear();
                    late.bytes = 0;
                }
                late.bytes += frame.data.len();
                late.kept.push(frame.data.to_vec());
                if late.kept.len() > LATE_MOST_FRAMES || late.bytes > LATE_MOST_BYTES {
                    tracing::info!(
                        "the GPU decoder was not found in time; this session decodes in software"
                    );
                    self.late = None;
                }
                return;
            }
            Ok(Ok(found)) => Some(found),
            Ok(Err(e)) => {
                tracing::warn!("no GPU decoder ({e:#}); using software");
                None
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(late) = self.late.take() else {
            return;
        };
        let Some(codec) = self.decoder.as_ref().map(Decoder::codec) else {
            return;
        };
        let Some(gpu) = found
            .and_then(|found| found.take(codec).ok())
            .filter(|gpu| gpu.backend() != Backend::Software)
        else {
            return;
        };
        // A keyframe starts it by itself; otherwise what was kept does.
        let first = if frame.meta.keyframe {
            Vec::new()
        } else {
            late.kept
        };
        match Warming::start(gpu, first, None) {
            Ok(warming) => {
                self.warming = Some(warming);
                self.say_started(chroma);
            }
            Err(back) => tracing::debug!("the GPU decoder could not start: {:#}", back.1),
        }
    }
}

impl<F: FnMut(Fresh<'_, '_>) + Send + 'static> Decoding<F> {
    /// The decoder opened ahead takes over, when it is for this stream:
    /// `codec` in `chroma`, starting at `keyframe` where the caller has it.
    /// Whether one did.
    fn take_ahead(&mut self, codec: Codec, chroma: Chroma, keyframe: Option<&[u8]>) -> bool {
        let Some(ahead) = self.ahead.as_ref() else {
            return false;
        };
        let its = ahead.warming.codec == codec
            && ahead.chroma == chroma
            && keyframe.is_none_or(|data| pace_client::parameter_sets(codec, data) == ahead.sets);
        if !its {
            if ahead.since.elapsed() >= AHEAD_MOST {
                self.ahead = None;
            }
            return false;
        }
        let Some(mut ahead) = self.ahead.take() else {
            return false;
        };
        // Still starting: the stream's first pictures go the way a new
        // stream's do.
        let Some(gpu) = ahead.warming.caught_up() else {
            return false;
        };
        tracing::info!(
            "decoding {} {} on {:?} from here, opened ahead",
            codec.label(),
            chroma.label(),
            gpu.backend()
        );
        (self.warming, self.late) = (None, None);
        let old = self.decoder.replace(gpu);
        self.retire(old);
        self.decoded_any = false;
        true
    }

    /// Closes a decoder the stream is done with on a thread of its own,
    /// once the stream holds still: a GPU decoder takes tens of milliseconds
    /// to close (48 ms for Vulkan Video's on an RTX 3070), which the next
    /// picture would wait for, and closing it holds up the GPU's other work
    /// meanwhile: the presenter's (a picture 27 ms late, a second after the
    /// change), and above all a presenter that makes its pictures anew for
    /// a new format (`present_vk.c`, `make_pictures`).
    fn retire(&mut self, old: Option<Decoder>) {
        let Some(old) = old else {
            return;
        };
        self.closing.retain(|t| !t.is_finished());
        let (control, retired) = (self.control.clone(), Instant::now());
        let handed = Arc::new(Mutex::new(Some(old)));
        let thread = {
            let handed = handed.clone();
            std::thread::Builder::new()
                .name("decoder-closing".into())
                .spawn(move || {
                    // Still for a moment, or the most it is kept.
                    loop {
                        let age = retired.elapsed();
                        if age >= RETIRE_MOST || (age >= RETIRE_AFTER && control.still(STILL_FOR)) {
                            break;
                        }
                        std::thread::sleep(STILL_FOR / 2);
                    }
                    drop(handed.locked().take())
                })
        };
        match thread {
            Ok(thread) => self.closing.push(thread),
            // Closed here, then.
            Err(_) => drop(handed.locked().take()),
        }
    }
}

impl<F> Drop for Decoding<F> {
    /// The session is over: its decoders close here, on the frame thread
    /// (one starting closes on its own), before anyone waiting for that is
    /// told.
    fn drop(&mut self) {
        (self.warming, self.ahead) = (None, None);
        // A probe still running is waited for, a moment at most, and its
        // decoders close here too: left to its own thread, they closed
        // after "ended" was said, while the program exited, and NVIDIA's
        // driver crashed on its way out.
        let probing = match (self.late.take(), self.probed.take()) {
            (Some(late), _) => Some(late.found),
            (None, Some(Probed::Later(found))) => Some(found),
            _ => None,
        };
        if let Some(found) = probing {
            drop(found.recv_timeout(PROBE_GONE));
        }
        (self.decoder, self.waiting) = (None, None);
        // Those waiting for the stream to hold still close now.
        self.control.frame_us.store(0, Ordering::Relaxed);
        for thread in self.closing.drain(..) {
            let _ = thread.join();
        }
        *self.control.ended.locked() = true;
        self.control.over.notify_all();
    }
}

impl<F: FnMut(Fresh<'_, '_>) + Send + 'static> FrameSink for Decoding<F> {
    fn stream(&mut self, codec: Codec, chroma: Chroma, size: (u32, u32)) {
        self.control.note_stream();
        let threads = self.threads;
        let same_chroma = self.chroma.is_none_or(|c| c == chroma);
        self.chroma = Some(chroma);
        // A GPU decoder still starting goes back in place first.
        self.end_warming();
        // The first connection takes the decoder that was tried for it.
        if let Some(probed) = self.probed.take() {
            let probed = match probed {
                Probed::Now(decoders) => Ok(decoders),
                Probed::Later(found) => match found.try_recv() {
                    Ok(probed) => probed,
                    // Still being tried, and the stream is here: software
                    // decodes it meanwhile, where it starts sooner than
                    // the wait would end.
                    Err(std::sync::mpsc::TryRecvError::Empty)
                        if (size.0 as u64 * size.1 as u64) <= WARM_MOST_PIXELS =>
                    {
                        match Decoder::open(Backend::Software, codec, threads) {
                            Ok(software) => {
                                tracing::debug!(
                                    "the stream is here before the GPU decoder: software \
                                     decodes it meanwhile"
                                );
                                self.decoder = Some(software);
                                self.late = Some(Late {
                                    found,
                                    kept: Vec::new(),
                                    bytes: 0,
                                });
                                return self.say_started(chroma);
                            }
                            Err(_) => found.recv().unwrap_or_else(|_| {
                                Err(anyhow::anyhow!("the decoders' thread ended"))
                            }),
                        }
                    }
                    Err(_) => found
                        .recv()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("the decoders' thread ended"))),
                },
            };
            let probed = match probed {
                Ok(probed) => probed,
                // What the last run decoded with does not open now: as a
                // device that fails on the stream, software takes it.
                Err(e) => match Decoder::open(Backend::Software, codec, threads) {
                    Ok(software) => {
                        tracing::warn!("no GPU decoder ({e:#}); using software");
                        self.decoder = Some(software);
                        return self.say_started(chroma);
                    }
                    Err(_) => {
                        return self.fail(format!("Couldn't start the video decoder: {e:#}"));
                    }
                },
            };
            // Probed on the window's renderer's device: already where the
            // renderer draws from, and to leave it if that device goes.
            self.on_renderer = probed.on_renderer();
            match probed.take(codec) {
                Ok(decoder) => {
                    // AV1 in software beside a GPU that has none.
                    self.on_renderer &= decoder.backend() != Backend::Software;
                    self.decoder = Some(decoder);
                }
                Err(e) => {
                    return self.fail(format!(
                        "Couldn't start the video decoder for {}: {e:#}",
                        codec.label()
                    ));
                }
            }
            self.start_warming(size);
            return self.say_started(chroma);
        }
        // A new connection starts with a keyframe, so a decoder waiting
        // for one starts here, for the codec it was opened for or, on the
        // same device, another.
        let moved = self.waiting.take().and_then(|new| {
            if new.codec() == codec {
                Some(new)
            } else {
                new.reopen(codec, threads).ok()
            }
        });
        if let Some(new) = moved {
            tracing::info!(
                "decoding {} on the renderer's GPU device from here",
                codec.label()
            );
            self.decoder = Some(new);
            (self.on_renderer, self.decoded_any, self.need_key) = (true, false, false);
            self.control.keep_on_gpu.store(true, Ordering::Relaxed);
        }
        // Announced, and its decoder is open.
        if self.take_ahead(codec, chroma, None) {
            return self.say_started(chroma);
        }
        // A reconnected host that now sends another codec, after a restart
        // with other settings: a decoder for it on the same device, or in
        // software if that device cannot.
        let reopened = match &self.decoder {
            Some(decoder) if decoder.codec() == codec && same_chroma => None,
            Some(decoder) => Some(decoder.reopen(codec, threads).or_else(
                |e| match decoder.backend() {
                    Backend::Software => Err(e),
                    _ => Decoder::open(Backend::Software, codec, threads),
                },
            )),
            None => Some(Decoder::open(Backend::Software, codec, threads)),
        };
        match reopened {
            None => {}
            Some(Ok(new)) => {
                tracing::info!(
                    "the host now sends {} {}; decoder reopened on {:?}",
                    codec.label(),
                    chroma.label(),
                    new.backend()
                );
                self.on_renderer &= new.backend() != Backend::Software;
                let old = self.decoder.replace(new);
                self.retire(old);
                self.decoded_any = false;
            }
            Some(Err(e)) => {
                return self.fail(format!(
                    "Couldn't start the video decoder for {}: {e:#}",
                    codec.label()
                ));
            }
        }
        self.start_warming(size);
        self.say_started(chroma);
    }

    fn upcoming(&mut self, upcoming: Upcoming, ready: UpcomingReady) {
        self.ahead = None;
        let sets = pace_client::parameter_sets(upcoming.codec, &upcoming.start);
        // A decoder in software starts at once; one still being found or
        // started, or about to move to the renderer's device, is not
        // raced; and there must be something to start on.
        let gpu = self
            .decoder
            .as_ref()
            .filter(|d| {
                d.backend() != Backend::Software
                    && self.waiting.is_none()
                    && self.late.is_none()
                    && self.warming.is_none()
                    && !sets.is_empty()
            })
            .and_then(|d| d.reopen(upcoming.codec, self.threads).ok());
        let Some(gpu) = gpu else {
            return ready.say();
        };
        match Warming::start(gpu, vec![upcoming.start], Some(ready)) {
            Ok(warming) => {
                self.ahead = Some(OpenedAhead {
                    warming,
                    chroma: upcoming.chroma,
                    sets,
                    since: Instant::now(),
                });
            }
            Err(back) => tracing::debug!("no decoder opened ahead: {:#}", back.1),
        }
    }

    fn frame(&mut self, frame: Frame, received_us: u64) -> Taken {
        self.control
            .frame_us
            .store(pace_protocol::now_micros(), Ordering::Relaxed);
        // Not decoded, and whether to ask for a keyframe.
        let skipped = |want_key| Taken {
            decoded: false,
            pictured: false,
            want_key,
        };
        let stall = self.control.stall_ms.load(Ordering::Relaxed);
        if stall > 0 {
            let now = Instant::now();
            let due = *self.stall_at.get_or_insert(now + STALL_EVERY);
            if now >= due {
                self.stall_at = Some(now + STALL_EVERY);
                std::thread::sleep(Duration::from_millis(stall as u64));
            }
        }
        let threads = self.threads;
        let mut want_key = false;
        if self.control.swap_asked.swap(false, Ordering::Relaxed) {
            let asked = self.control.swap.locked().take();
            // The renderer's own decoder replaces whatever decodes now.
            if asked.is_some() {
                self.end_warming();
                (self.late, self.ahead) = (None, None);
            }
            match asked {
                Some(Swap::To(new)) => {
                    (self.waiting, self.asked_key, self.asks) = (Some(new), Some(Instant::now()), 1)
                }
                Some(Swap::Away) => {
                    self.waiting = None;
                    // Whatever this thread set since the window gave up.
                    self.control.keep_on_gpu.store(false, Ordering::Relaxed);
                    if let Some(decoder) = self.decoder.as_ref().filter(|_| self.on_renderer) {
                        // As it was first opened: the same kind of decoder
                        // on a device of its own, or software.
                        let fresh = Decoder::open(decoder.backend(), decoder.codec(), threads)
                            .or_else(|_| {
                                Decoder::open(Backend::Software, decoder.codec(), threads)
                            });
                        match fresh {
                            Ok(new) => {
                                tracing::info!(
                                    "decoding with {:?} on a device of its own again",
                                    new.backend()
                                );
                                self.decoder = Some(new);
                                (self.on_renderer, self.decoded_any) = (false, false);
                                (self.need_key, self.asked_key) = (true, Some(Instant::now()));
                            }
                            Err(e) => {
                                self.fail(format!("Couldn't start the video decoder again: {e:#}"));
                                return skipped(false);
                            }
                        }
                    }
                }
                None => {}
            }
        }
        if frame.meta.keyframe {
            let codec = self.decoder.as_ref().map(Decoder::codec);
            if let Some(new) = self.waiting.take().filter(|new| Some(new.codec()) == codec) {
                tracing::info!(
                    "decoding {} on the renderer's GPU device from here",
                    new.codec().label()
                );
                self.decoder = Some(new);
                (self.on_renderer, self.decoded_any) = (true, false);
                self.control.keep_on_gpu.store(true, Ordering::Relaxed);
            }
            self.need_key = false;
            // The same format at another size, for which a decoder starts
            // afresh all the same.
            if let (true, Some(codec)) = (self.ahead.is_some(), codec) {
                self.take_ahead(codec, chroma_of(self.chroma), Some(&frame.data));
            }
        } else if self.waiting.is_some() || self.need_key {
            // The keyframe was asked for with the swap; it is asked for
            // again each second it has not come. A decoder that only waits
            // to take over stops waiting after five: the pictures go on
            // being copied, as they were.
            if self
                .asked_key
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            {
                if self.waiting.is_some() && !self.need_key && self.asks >= 5 {
                    tracing::info!(
                        "no keyframe came for the move to the renderer's GPU device; \
                         pictures go on being copied through system memory"
                    );
                    self.waiting = None;
                } else {
                    (self.asked_key, self.asks) = (Some(Instant::now()), self.asks + 1);
                    want_key = true;
                }
            }
            if self.need_key {
                return skipped(want_key);
            }
        }
        // A GPU decoder still being found: this frame is kept for it, and
        // once found it starts on what was kept.
        if self.late.is_some() {
            self.tend_late(&frame, chroma_of(self.chroma));
        }
        // The GPU decoder starting beside: handed this frame too, or in
        // place from it, once it has caught up.
        if let Some(warming) = self.warming.as_mut() {
            match warming.feed(&frame.data) {
                None => {}
                Some(Ok(gpu)) => {
                    tracing::debug!("the GPU decoder takes over from software");
                    self.warming = None;
                    self.decoder = Some(gpu);
                }
                Some(Err(why)) => {
                    // As a device that cannot decode this stream: it goes
                    // on in software (`Backend::Auto` only).
                    tracing::warn!("GPU decoding failed ({why}); using software");
                    self.warming = None;
                    self.on_renderer = false;
                }
            }
        }
        let Some(decoder) = self.decoder.as_mut() else {
            return skipped(want_key);
        };
        decoder.keep_on_gpu(self.control.keep_on_gpu.load(Ordering::Relaxed));
        let garbled;
        let data: &[u8] = if self.control.garble.load(Ordering::Relaxed) {
            garbled = frame.data.iter().map(|b| b ^ 0x5a).collect::<Vec<u8>>();
            &garbled
        } else {
            &frame.data
        };
        let mut picture = match decoder.decode(data) {
            Ok(Some(p)) => p,
            // Taken, with no picture out of it yet.
            Ok(None) => {
                return Taken {
                    decoded: true,
                    pictured: false,
                    want_key,
                };
            }
            Err(e) if e.is::<decode::TooLarge>() => {
                self.fail(e.to_string());
                return skipped(false);
            }
            Err(e) => {
                // A device that opened but cannot decode this stream shows
                // itself on the first frames. When the choice was ours,
                // carry on in software instead of failing the session.
                if !self.decoded_any
                    && self.backend == Backend::Auto
                    && decoder.backend() != Backend::Software
                    && let Ok(software) = Decoder::open(Backend::Software, decoder.codec(), threads)
                {
                    tracing::warn!(
                        "{:?} decoding failed ({e:#}); using software",
                        decoder.backend()
                    );
                    self.decoder = Some(software);
                    self.on_renderer = false;
                } else {
                    tracing::warn!("a frame failed to decode ({e:#}); asking for a keyframe");
                    self.control.say_undecodable(format!("{e:#}"));
                }
                return skipped(true);
            }
        };
        self.decoded_any = true;
        let (decode_us, download_us) = (picture.decode_us, picture.download_us);
        let handing = Instant::now();
        (self.out)(Fresh {
            picture: &mut picture,
            meta: frame.meta,
            bytes: frame.data.len(),
            received_us,
        });
        self.control.note_decoded(received_us, frame.meta.keyframe);
        let t = &mut self.timed;
        t.0 += 1;
        t.1 += decode_us as u64;
        t.2 += download_us as u64;
        t.3 += handing.elapsed().as_micros() as u64;
        if t.0 == 120 {
            let n = t.0 as f32 * 1000.0;
            tracing::debug!(
                "decode {:.2} ms, read back from the GPU {:.2} ms, copy for display {:.2} ms",
                t.1 as f32 / n,
                t.2 as f32 / n,
                t.3 as f32 / n
            );
            *t = (0, 0, 0, 0);
        }
        Taken {
            decoded: true,
            pictured: true,
            want_key,
        }
    }
}

/// Copies a plane without the decoder's row padding.
pub fn copy_plane(dst: &mut Vec<u8>, src: &[u8], stride: usize, width: usize, height: usize) {
    dst.resize(width * height, 0);
    if stride == width {
        dst.copy_from_slice(&src[..width * height]);
        return;
    }
    for (row_out, row_in) in dst.chunks_exact_mut(width).zip(src.chunks(stride)) {
        row_out.copy_from_slice(&row_in[..width]);
    }
}

/// What a session's decoder offers a host, found before connecting.
pub fn probe(backend: Backend, threads: usize) -> anyhow::Result<Decoders> {
    let decoders = decode::Decoders::probe(backend, threads)?;
    tracing::info!(
        "decoding with {:?}: {}",
        decoders.backend(),
        decoders.describe()
    );
    Ok(decoders)
}
