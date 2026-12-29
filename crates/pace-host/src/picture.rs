//! The picture: this computer's screen for as long as any device has it
//! open. It belongs to the computer, not to a session.
//!
//! The first device to open the computer opens the picture: one capture,
//! one encoder, one thread that injects input and one that watches the
//! pointer. Every device after it joins. Each frame is captured and
//! encoded once, cut into datagrams once with its parity computed once
//! ([`frames`]), and the same bytes are handed to every viewer's own
//! queue, counted by reference and never copied. From there each session
//! sends them at its own pace (`crate::session`).
//!
//! When the devices viewing are too unlike for one encode (a link under
//! half the best one's rate, a device that does not decode the format, a
//! guest that does not keep up), the picture is encoded a second time for
//! them: the low rung ([`rungs`]). Each device rides one rung at a time
//! and is moved at a keyframe. Never more than two encodes.
//!
//! | Each viewer's own | Shared by everyone on a rung |
//! |---|---|
//! | Pacing, QUIC's window, probes, receiver reports | Codec and chroma: the best its riders decode |
//! | How much of a frame's parity it is sent | Size: fits the largest viewer's screen, less on the low rung when its links call for it |
//! | Resends, from the rung's store of sent frames | Frame rate and bitrate: its slowest rider's |
//! | Its queue of frames, which it alone loses by falling behind | Keyframes: one serves all who asked |
//!
//! Nothing a viewer does waits on another: the capture goes on as soon as
//! one viewer whose link works has room for the next frame, a viewer that
//! falls [`QUEUE_MOST`] frames behind loses its own queue and starts
//! again at the next keyframe, the low rung is encoded only when one of
//! its riders has room, and no lock is held across a send.
//!
//! What the picture shows (a monitor, every monitor, a screen made for a
//! viewer) and the privacy screen are the computer's too: any viewer may
//! change them, and the last choice wins.

pub mod frames;
pub mod gate;
pub mod hands;
pub mod order;
pub mod place;
pub mod rungs;

use crate::{
    encode::{
        self, Format,
        policy::{self, Band, Ends, Sample, Switcher},
    },
    platform::{DesktopArea, Monitors, Pointer, PointerWatcher, Shown, ViewerScreen},
    session::{Motion, StreamSettings},
    steer::{self, Knobs, Wants},
};
use anyhow::Context;
use bytes::Bytes;
use hands::{InputJob, InputThread};
use pace_network::{Conn, Fingerprint, RateHandle};
use pace_protocol::{
    control::{Codec, Control, GivesUp, MAX_VIEWERS, RateState, Upcoming, Viewer as ViewerEntry},
    now_micros,
    video::{FrameMeta, RecoveryRequest, ResendRequest, is_before},
};
use rungs::{LOW, Low, MAIN, Reading};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::watch;

mod hub;
mod recovery;
mod viewer;

pub use hub::*;
pub use recovery::*;
pub use viewer::*;

/// Sent frames kept for resend requests, for every viewer. A request comes
/// at most a give-up bound after the frame (about two round trips and a
/// frame interval), so 64 frames cover a 250 ms round trip at 120 fps.
const HISTORY_FRAMES: usize = 64;
/// And at most this many bytes of them, so a run of keyframes cannot grow
/// the store without limit.
const HISTORY_BYTES: usize = 32 << 20;

/// Frames a viewer may have waiting before the capture waits for it: two
/// frames of slack, enough to absorb a scheduling hiccup, small enough
/// that a slow network slows capture instead of building a queue. The
/// capture goes on as soon as one viewer whose link works has this room.
pub const QUEUE_ROOM: usize = 2;

/// Frames a viewer may fall behind the others before it loses its queue
/// and starts again at the next keyframe: as many as the store keeps for
/// resends. Only a viewer slower than another gets past [`QUEUE_ROOM`].
pub const QUEUE_MOST: usize = HISTORY_FRAMES;

/// The least time between two keyframes that viewers asked for (a lost
/// frame, a device joining): one serves everyone who asked meanwhile.
pub const KEY_EVERY: Duration = Duration::from_millis(250);

/// How long after a viewer leaves the picture's size and format are
/// looked at again. A device that reconnects comes back within this, and
/// the encoder is not restarted twice for it.
const SETTLE: Duration = Duration::from_secs(5);

/// How long after a device joins its link counts as measured: before
/// that, the others are not told it is what holds the picture down.
const MEASURED_AFTER: Duration = Duration::from_secs(8);

/// How long a picture's threads get to let go of the screen and the
/// encoder before the next one opens regardless.
const LETS_GO: Duration = Duration::from_secs(3);

/// How long a host that is stopping waits for every picture's threads to
/// let go of the screens and the encoders. They take a fraction of a
/// second, and over a second with the GPU's memory nearly full.
pub const STOP_WAIT: Duration = Duration::from_secs(5);

/// How long the picture stays open after its last viewer leaves, for that
/// device to come back to: a reconnect, or a change of picture preset,
/// then finds the screen and the encoder open rather than spending 100 to
/// 400 ms opening them again. Nothing is grabbed or encoded meanwhile.
const WARM_FOR: Duration = Duration::from_secs(5);

/// A viewer's screen with no limit, as `Viewer::display` holds it.
const NO_LIMIT: u64 = 0;

/// The next picture's number (`Picture::key`).
static NEXT_PICTURE: AtomicU64 = AtomicU64::new(1);

/// Why a second screen's menu offers neither the privacy screen nor One
/// Screen: it is for someone at the computer, whose monitors stay as they
/// are.
const SECOND_LEAVES: &str = "a second screen leaves the computer's own monitors as they are";

/// `list` as the viewers of picture `key` are told it: a screen another
/// picture made for a device is named for that device, and a second
/// screen's picture offers nothing that would blank or turn off the
/// computer's monitors.
fn listed(key: u64, second: bool, mut list: Monitors) -> Monitors {
    for m in &mut list.monitors {
        if let Some(name) = crate::display::made::named(key, &m.id) {
            m.name = name;
        }
    }
    if second {
        let no = || pace_protocol::monitor::Offer::No(SECOND_LEAVES.to_owned());
        if let Some(privacy) = &mut list.privacy {
            privacy.can = no();
        }
        if let Some(one) = &mut list.one_screen {
            one.can = no();
        }
    }
    list
}

/// Whether a device asking to view (`peer`; `second` when it asks as a
/// second screen) may be let in to a picture made for `made_for`: a
/// second screen's picture (`Some`) only for that device as a second
/// screen, and the computer's own picture (`None`) never for a second
/// screen. Which device sees which screen is decided here as well as by
/// the hub's routing (`Hub::join`), so no slip there shows a device a
/// screen made for another.
fn admits(made_for: Option<Fingerprint>, peer: Fingerprint, second: bool) -> bool {
    match made_for {
        Some(device) => second && device == peer,
        None => !second,
    }
}

/// Where the capture thread waits for a viewer with room for the next
/// frame.
#[derive(Default)]
struct Room {
    lock: Mutex<()>,
    freed: Condvar,
    /// Whether the capture thread is waiting, so a viewer taking a frame
    /// wakes it only then.
    waiting: AtomicBool,
}

impl Room {
    /// A viewer took a frame, or something else changed that the capture
    /// thread may be waiting for.
    fn made(&self) {
        if self.waiting.load(Ordering::Acquire) {
            let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.freed.notify_all();
        }
    }
}

/// How the picture ended, when it was not by everyone leaving.
#[derive(Debug, Clone)]
pub enum Ended {
    /// The encoder in use stopped. Viewers are made to connect again,
    /// which chooses among the encoders that still work.
    EncoderGaveOut(String),
    /// Capture, encoding or input failed on this machine: the reason, as
    /// the viewers are told it, and whether an error is logged as local.
    Failed { reason: String },
}

/// What the picture is made to now, kept by the capture thread.
#[derive(Debug, Clone)]
pub struct Made {
    pub format: Format,
    /// The size the encoder makes, and the size of what is captured.
    pub sent: (u32, u32),
    pub source: (u32, u32),
    /// The encoder in use, in words for a person.
    pub encoder: String,
}

/// What the viewers have in common, and what changes it.
struct Planning {
    /// What this host encodes, and of that on a GPU, as found when the
    /// picture opened.
    encodable: Vec<Format>,
    encoded_hw: Vec<Format>,
    /// Whether the picture was scaled before encoding when it opened.
    scaled: bool,
    /// Follows the links' readings; asked for a format only while the
    /// host's settings let the stream adapt.
    switcher: Switcher,
    /// The size limit last given to the capture thread.
    fit: Option<(u32, u32)>,
    /// The viewer whose screen a screen made for a viewer follows: the
    /// one that opened the picture, or the last to choose such a screen.
    owner: Option<u32>,
    /// A viewer left: the size and the format are looked at again then.
    settle: Option<Instant>,
    /// The viewers the main rung's format is chosen for (the owner's
    /// devices that are to ride it), and those that are to ride the low
    /// rung, by number, as last looked at: a format is chosen again only
    /// when one of them changes.
    company: Vec<u32>,
    low_company: Vec<u32>,
}

impl Planning {
    /// Whether this host makes `codec` at all.
    fn makes(&self, codec: Codec) -> bool {
        self.encodable.iter().any(|f| f.codec == codec)
    }
}

/// The pointer's place as a viewer last put it, for telling the others
/// where it is on a system that cannot say: x in the high 16 bits of the
/// low 32, y in the low 16, and a count above them that changes with
/// every one.
#[derive(Default)]
pub struct Hint(AtomicU64);

impl Hint {
    pub fn put(&self, x: u16, y: u16) {
        let count = (self.0.load(Ordering::Relaxed) >> 32).wrapping_add(1);
        self.0
            .store(count << 32 | (x as u64) << 16 | y as u64, Ordering::Relaxed);
    }

    /// The position and its count; a count of 0 means none was put.
    fn get(&self) -> (u32, u16, u16) {
        let v = self.0.load(Ordering::Relaxed);
        ((v >> 32) as u32, (v >> 16) as u16, v as u16)
    }
}

pub struct Picture {
    settings: StreamSettings,
    /// Keeps the computer's display awake while a viewer wants pictures.
    awake: crate::awake::Keeper,
    /// This host's number for the picture, for what is kept of each
    /// picture outside it (the made screens, the sign).
    pub(super) key: u64,
    /// A second screen's picture: the device it was made for, which alone
    /// views it ([`admits`]). It shows the screen made for that device,
    /// and the computer's own monitors are not its to blank or turn off.
    pub(super) second: Option<Fingerprint>,
    stop: Arc<AtomicBool>,
    /// The device whose connection dropped as it left, when it was the
    /// last to leave ([`Picture::note_leaving`]).
    lost: Mutex<Option<Fingerprint>>,
    /// Who is viewing, in the order they joined. Held only to read or
    /// change the list, never across a wait or a send.
    viewers: Mutex<Vec<Arc<Viewer>>>,
    next_id: AtomicU32,
    /// The knobs of the main rung's riders put together, for the capture
    /// thread.
    pub wants: Wants,
    /// A rider of the main rung needs a keyframe.
    want_key: AtomicBool,
    /// A rider of the main rung has nothing from a frame on: [`ASKED`],
    /// the earliest frame asked from, and [`KEY_IF_NOT`] when a keyframe
    /// answers where a recovery frame cannot; or 0
    /// (`Picture::ask_recovery`).
    want_recover: AtomicU64,
    /// The highest ceiling any viewer is steered under, in kb/s
    /// (`Picture::follow_ceilings`): what the capture thread opens an
    /// encoder at.
    ceiling_kbps: AtomicU32,
    /// Whether each rung's encoder (main, low) made a recovery frame the
    /// last time one was asked for: a request is then expected to be
    /// answered, and what the answer skips is not sent meanwhile
    /// (`Viewer::supersede`). Each starts hopeful and follows the encoder.
    answers: [AtomicBool; 2],
    /// The low rung: what its riders call for, and whether it can be had.
    pub low: Low,
    /// One of the owner's devices is viewing: a guest then has no say in
    /// what they are sent.
    owners_here: AtomicBool,
    /// A viewer's latest choice of what to show.
    choice: frames::Choice,
    /// A new size limit for the picture (`frames::pack_display`, with
    /// `frames::ANY_SIZE` for none), or zero for no news.
    new_fit: AtomicU64,
    /// The owner's screen changed, which a screen made for it follows; or
    /// zero.
    new_screen: AtomicU64,
    /// A viewer's last word on the privacy screen: 1 for on, 2 for off, 0
    /// for none since the capture thread looked.
    new_privacy: AtomicU32,
    /// Moves when a viewer asks for the pointer in the picture or stops,
    /// or leaves: the capture thread then looks at who asks.
    pointer_asked: AtomicU32,
    /// Whether the picture carries the pointer now, as the capture said.
    pointer_drawn: watch::Sender<bool>,
    /// A viewer's last word on One Screen, for the capture thread: `None`
    /// for none since it looked, `Some(None)` for off. `one_news` says
    /// there is one without a lock.
    new_one: Mutex<Option<Option<crate::display::one::Want>>>,
    one_news: AtomicBool,
    /// The device that turned One Screen on: it ends as that one leaves.
    one_by: Mutex<Option<Fingerprint>>,
    /// The guest's screen the picture last went to with only guests
    /// viewing, and what it showed then (`Picture::follow_guests`).
    followed: Mutex<Option<(String, Shown)>>,
    /// The viewer that asked for it sized to its screen, which it follows
    /// when that screen says its size (or another one) after asking.
    one_sized_for: Mutex<Option<(u32, ViewerScreen)>>,
    /// Which device last asked for a made screen, and for the privacy
    /// screen: the connected sign names them while they stand.
    asked_by: Mutex<(Option<Fingerprint>, Option<Fingerprint>)>,
    /// A viewer's last word on how a made screen joins: 1 for main, 2 for
    /// beside, 0 for none since the capture thread looked.
    new_join: AtomicU32,
    /// Viewers waiting to hear whether someone is at the computer, which
    /// the frame loop reads off the capture.
    someone_asks: Mutex<Vec<tokio::sync::oneshot::Sender<bool>>>,
    someone_asked: AtomicBool,
    /// Each rung's frames sent lately.
    store: [Mutex<Store>; 2],
    room: Room,
    planning: Mutex<Planning>,
    made: Mutex<Made>,
    capture_name: String,
    /// A count that moves when the pointer's shape changes, a rung's
    /// picture changes scale or a viewer moves to another rung (each
    /// session then sends its viewer the shape at the scale of the rung
    /// it rides, `Picture::cursor_for`); the screen the computer shows,
    /// its monitors, and a count that moves when the list of viewers
    /// changes: each session passes every change on to its viewer, and a
    /// viewer that joins is told how things stand.
    cursor: watch::Sender<u64>,
    showing: watch::Sender<Option<Control>>,
    monitors: watch::Sender<Monitors>,
    here: watch::Sender<u64>,
    /// What each rung's stream is about to change to, or last did
    /// ([`Picture::tell_upcoming`]), and the last change's number.
    upcoming: watch::Sender<Ahead>,
    upcoming_id: AtomicU32,
    shape: frames::PointerShape,
    /// The computer shows its sign-in screen, its lock screen or a
    /// permission prompt, as far as this host can tell: a guest then gets
    /// no picture and none of its input is taken.
    pub blind: Arc<AtomicBool>,
    /// What the picture shows of the desktop, which a focus hint's place
    /// and the pointer's are fractions of.
    pub shown_area: Arc<Mutex<DesktopArea>>,
    /// Where viewers last put the pointer.
    pub hint: Hint,
    input: std::sync::mpsc::Sender<InputJob>,
    ended: watch::Sender<Option<Ended>>,
    closed: watch::Sender<bool>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
}

impl Picture {
    /// What `viewers` (those a rung is made for) and this host's encoders
    /// can do together.
    fn ends<'a>(
        &self,
        planning: &Planning,
        viewers: impl Iterator<Item = &'a Arc<Viewer>> + Clone,
    ) -> Ends {
        let all = |has: &dyn Fn(&Offer) -> bool| viewers.clone().all(|v| has(&v.offer));
        let owners = viewers.clone().any(|v| v.guest.is_none());
        let common = |list: &dyn Fn(&Offer) -> &Vec<Codec>| -> Vec<Codec> {
            // In the order of the viewer that has been here longest.
            viewers.clone().next().map_or_else(Vec::new, |first| {
                list(&first.offer)
                    .iter()
                    .copied()
                    .filter(|c| all(&|o| list(o).contains(c)))
                    .collect()
            })
        };
        Ends {
            offered: common(&|o| &o.codecs),
            offered_444: common(&|o| &o.codecs_444),
            decoded_hw: common(&|o| &o.codecs_hw),
            encodable: planning.encodable.clone(),
            encoded_hw: planning.encoded_hw.clone(),
            only: self.settings.codec.only(),
            asked: None,
            chroma: self.settings.chroma,
            h264_first: encode::h264_first(
                self.settings.codec,
                planning.scaled,
                self.wants.pixels.load(Ordering::Relaxed),
                all(&|o| o.scaled_hevc),
            ),
            motion: viewers.clone().all(|v| {
                v.max_fps().clamp(1, self.settings.max_fps) > frames::SMOOTH_FPS
                    || v.gives_up() == GivesUp::Size
            }),
        }
        // A guest's setting is asked for only where no owner's device
        // shares the picture: a guest never chooses the owner's.
        .asking(
            viewers
                .clone()
                .filter(|v| !owners || v.guest.is_none())
                .filter_map(|v| v.offer.asked),
        )
    }

    fn lock_viewers(&self) -> MutexGuard<'_, Vec<Arc<Viewer>>> {
        self.viewers.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_planning(&self) -> MutexGuard<'_, Planning> {
        self.planning.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What the picture is made to now.
    pub fn made(&self) -> Made {
        self.made.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Whether the picture shows a screen made for a viewer.
    fn shows_made(&self) -> bool {
        self.monitors.borrow().shown == Shown::Fitted
    }

    pub fn capture_name(&self) -> &str {
        &self.capture_name
    }

    /// The frame rate and bitrate every viewer can take: the lowest any
    /// asked for, within the host's own.
    fn caps(&self, viewers: &[Arc<Viewer>]) -> (u32, u32) {
        let fps = viewers
            .iter()
            .map(|v| v.max_fps().clamp(1, self.settings.max_fps))
            .min()
            .unwrap_or(self.settings.max_fps);
        let kbps = viewers
            .iter()
            .map(|v| self.cap_of(v))
            .min()
            .unwrap_or(crate::session::ASKED_CEILING_KBPS);
        (fps, kbps)
    }

    /// The most `viewer` is sent of the picture as it is now.
    fn cap_of(&self, viewer: &Viewer) -> u32 {
        let motion = Motion {
            pixels: self.wants.pixels.load(Ordering::Relaxed),
            fps: viewer.max_fps().clamp(1, self.settings.max_fps),
        };
        self.settings
            .cap_for(viewer.bitrate_asked(), viewer.guest.is_some(), motion)
    }

    /// Steers each viewer to the ceiling of the picture as it is now: one
    /// whose size or frame rate changed needs other bits. A change
    /// under a tenth is let be, as each has the steering look at the path
    /// again.
    fn follow_ceilings(&self, viewers: &[Arc<Viewer>]) {
        for v in viewers {
            let (cap, was) = (self.cap_of(v), v.cap_kbps.load(Ordering::Relaxed));
            if cap.abs_diff(was) * 10 > was {
                v.cap_kbps.store(cap, Ordering::Relaxed);
                v.knobs.ask(steer::Asked {
                    cap_kbps: cap,
                    floor_kbps: self.settings.min_bitrate_kbps.min(cap),
                    max_fps: v.max_fps().clamp(1, self.settings.max_fps),
                    gives_up: v.gives_up(),
                    delay_first: v.asked_delay_first.load(Ordering::Relaxed),
                });
            }
        }
        if let Some(most) = viewers
            .iter()
            .map(|v| v.cap_kbps.load(Ordering::Relaxed))
            .max()
        {
            self.ceiling_kbps.store(most, Ordering::Relaxed);
        }
    }

    /// A viewer for `asking`, and its steering, for a picture of `pixels`.
    fn seat(
        &self,
        asking: Asking,
        pixels: u64,
    ) -> (
        Arc<Viewer>,
        (steer::Plan, crate::rate::Controller, crate::rate::Ladder),
    ) {
        let fps = asking.offer.max_fps.clamp(1, self.settings.max_fps);
        let cap = self.settings.cap_for(
            asking.offer.bitrate_kbps,
            asking.guest.is_some(),
            Motion { pixels, fps },
        );
        // Rate control (crate::steer): one target for everything this
        // viewer is sent, steered from its path between the floor and the
        // cap, and spent on the encoder, parity, frame rate and size.
        let plan = steer::Plan {
            peer: asking.peer,
            cap_kbps: cap,
            floor_kbps: self.settings.min_bitrate_kbps.min(cap),
            adaptive: self.settings.adaptive,
            shape: crate::rate::Shape {
                pixels,
                max_fps: fps,
                parity: self.settings.fec_percent,
                audio_kbps: asking.audio_kbps,
                // Every host scales: a Mac in its capture, the others in
                // the encoder (on the GPU, or on the CPU for OpenH264,
                // where a smaller picture costs less to encode than the
                // scaling).
                can_scale: true,
                gives_up: asking.offer.gives_up,
            },
            delay_first: asking.offer.delay_first,
            metered: asking.metered,
            probed: asking.probed.as_ref().and_then(steer::Probed::now),
        };
        if asking.metered {
            tracing::info!("the viewer's link is metered: starting lower, and no probes");
        }
        let (controller, ladder, knobs) = steer::start(&plan);
        let viewer = Arc::new(Viewer {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            name: asking.name,
            device: asking.peer,
            // A guest is shut out until it is judged, as it joins.
            unseen: Arc::new(AtomicBool::new(asking.guest.is_some())),
            unseen_why: AtomicU8::new(0),
            screens_judged: AtomicU32::new(0),
            guest: asking.guest,
            max_datagram: AtomicU32::new(asking.conn.max_datagram_size().unwrap_or(1100) as u32),
            conn: asking.conn,
            link: asking.link,
            knobs,
            asked_fps: AtomicU32::new(asking.offer.max_fps),
            asked_kbps: AtomicU32::new(asking.offer.bitrate_kbps),
            cap_kbps: AtomicU32::new(cap),
            asked_gives_up_size: AtomicBool::new(asking.offer.gives_up == GivesUp::Size),
            asked_delay_first: AtomicBool::new(asking.offer.delay_first),
            offer: asking.offer,
            display: AtomicU64::new(
                asking
                    .display
                    .map_or(NO_LIMIT, |[w, h]| frames::pack_display(w, h, asking.scale)),
            ),
            view: AtomicU64::new(frames::pack_view(asking.view)),
            queue: Mutex::new(VecDeque::with_capacity(QUEUE_ROOM + 1)),
            ready: tokio::sync::Notify::new(),
            rung: AtomicU8::new(MAIN),
            aim: AtomicU8::new(MAIN),
            last_us: AtomicU64::new(0),
            sent_h264: AtomicBool::new(false),
            standing: Mutex::default(),
            resync: AtomicBool::new(true),
            since_us: AtomicU64::new(0),
            from_frame: AtomicU32::new(0),
            down: AtomicBool::new(false),
            keys: KeyInFlight::default(),
            warm: AtomicU32::new(0),
            recovering: Recovering::default(),
            decoded: AtomicU64::new(0),
            moved_us: AtomicU64::new(0),
            follows_pointer: AtomicBool::new(false),
            draws_pointer: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            pointer_seq: AtomicU32::new(0),
            joined: Instant::now(),
        });
        // Before any of its events: the injector holds a guest to its
        // seat from the first one.
        if let Some(guest) = &viewer.guest {
            let _ = self.input.send(InputJob::Guest(
                viewer.id,
                guest.seat.clone(),
                viewer.unseen.clone(),
            ));
        }
        (viewer, (plan, controller, ladder))
    }

    /// Opens the picture for the first device to view: the screen, the
    /// encoder, the input and the pointer.
    async fn open(asking: Asking, mut settings: StreamSettings) -> anyhow::Result<Joined> {
        // Its capture, input and pointer follow one another, never
        // another picture's (`Screen::for_picture`).
        settings.screen = settings.screen.for_picture();
        // A display that is asleep has no picture to open, or a black one.
        let awake = crate::awake::Keeper::start(&settings.screen);
        let _ = tokio::time::timeout(crate::awake::LONGEST, awake.wanted(true)).await;
        let stop = Arc::new(AtomicBool::new(false));
        let opening = Instant::now();
        let first = frames::First {
            second: asking.second,
            offer: asking.offer.clone(),
            display: asking.display,
            scale: asking.scale,
            view: asking.view,
            show: asking.show.clone(),
            privacy: asking.privacy,
            join: asking.join,
            join_soft: asking.join_soft,
            upright: asking.upright,
            metered: asking.metered,
            // What this viewer's last session showed of the path, if it
            // was recent.
            known_kbps: steer::last_kbps(asking.peer),
            device: asking.peer,
            guest: asking.guest.is_some(),
        };
        // Opening the display and the encoder blocks, so it runs off the
        // async threads. The first format, best first, that opens is used.
        let opened = {
            let settings = settings.clone();
            tokio::task::spawn_blocking(move || frames::open(&settings, first)).await??
        };
        // An encoder on the CPU: this picture is held to the size one
        // keeps up with, for every device that views it.
        let mut settings = settings;
        settings.most_pixels = opened.most_pixels;
        let (area, pieces) = (opened.capture.area(), opened.capture.pieces());
        // Closed to guests until the screen is known to be the desktop.
        let blind = gate::new();
        let InputThread {
            events: input,
            failed: input_failed,
            thread: input_thread,
        } = InputThread::start(
            settings.screen.clone(),
            area,
            pieces,
            stop.clone(),
            blind.clone(),
        )
        .await?;
        // A screen chosen and not there: the picture opens black, and the
        // viewer's input reaches nothing.
        use crate::platform::ScreenCapture as _;
        if opened.capture.withheld() {
            let _ = input.send(InputJob::Withheld(true));
        }
        tracing::debug!(
            "opened the screen, encoder and input in {:.0} ms",
            opening.elapsed().as_secs_f64() * 1000.0
        );
        // The first keyframe is made at the rate the viewer starts at: what
        // its start probe read of the path, when it reads in time.
        if let Some(probed) = &asking.probed {
            probed.wait().await;
        }
        let key = NEXT_PICTURE.fetch_add(1, Ordering::Relaxed);
        let monitors = listed(key, asking.second, order::tidy(opened.capture.monitors()));
        if monitors.monitors.len() > 1 {
            tracing::info!("{}", frames::describe_monitors(&monitors));
        }
        // Kept for the owner's choice of a guest's screen, and the main
        // monitor named for invites that see it alone: the computer's own
        // picture's, never a second screen's.
        if !asking.second {
            crate::guests::saw(&monitors);
        }
        let capture_name = opened.capture.describe();
        tracing::info!("capturing the screen with {capture_name}");
        let format = opened.encoder.format();
        let made = Made {
            format,
            sent: opened.sent,
            source: (opened.capture.width(), opened.capture.height()),
            encoder: opened.encoder.describe(),
        };
        let fit = asking
            .display
            .map(|d| frames::within(d, asking.view, monitors.shown == Shown::Fitted))
            .map(|[w, h]| (w, h));
        let fps = asking.offer.max_fps.clamp(1, settings.max_fps);
        let kbps = opened.plan.bitrate_kbps;
        let pixels = made.sent.0 as u64 * made.sent.1 as u64;
        let shape = frames::PointerShape::default();
        // The picture's first scale, before the pointer's first shape.
        shape.rescale(MAIN, made.sent, made.source);
        let picture = Arc::new(Picture {
            awake,
            key,
            second: asking.second.then_some(asking.peer),
            lost: Mutex::new(None),
            stop: stop.clone(),
            viewers: Mutex::default(),
            next_id: AtomicU32::new(1),
            wants: Wants {
                h264_baseline: AtomicBool::new(asking.offer.h264_baseline),
                ..Wants::default()
            },
            want_key: AtomicBool::new(false),
            want_recover: AtomicU64::new(0),
            ceiling_kbps: AtomicU32::new(kbps),
            answers: [AtomicBool::new(true), AtomicBool::new(true)],
            low: Low::default(),
            owners_here: AtomicBool::new(false),
            choice: frames::Choice::default(),
            new_fit: AtomicU64::new(0),
            new_screen: AtomicU64::new(0),
            new_privacy: AtomicU32::new(0),
            pointer_asked: AtomicU32::new(0),
            pointer_drawn: watch::Sender::new(false),
            new_one: Mutex::new(None),
            one_news: AtomicBool::new(false),
            one_by: Mutex::new(None),
            followed: Mutex::new(None),
            one_sized_for: Mutex::new(None),
            new_join: AtomicU32::new(0),
            someone_asks: Mutex::default(),
            someone_asked: AtomicBool::new(false),
            asked_by: Mutex::new((
                (asking.show == Some(Shown::Fitted)).then_some(asking.peer),
                asking.privacy.then_some(asking.peer),
            )),
            store: [Mutex::new(Store::new()), Mutex::new(Store::new())],
            room: Room::default(),
            planning: Mutex::new(Planning {
                encodable: opened.ends.encodable.clone(),
                encoded_hw: opened.ends.encoded_hw.clone(),
                scaled: opened.scaled,
                switcher: Switcher::new(opened.ends, opened.band, format),
                fit,
                owner: None,
                settle: None,
                company: Vec::new(),
                low_company: Vec::new(),
            }),
            made: Mutex::new(made.clone()),
            capture_name,
            cursor: watch::Sender::new(0),
            showing: watch::Sender::new(None),
            monitors: watch::Sender::new(monitors.clone()),
            here: watch::Sender::new(0),
            upcoming: watch::Sender::new([None, None]),
            upcoming_id: AtomicU32::new(0),
            shape,
            blind,
            shown_area: Arc::new(Mutex::new(area)),
            hint: Hint::default(),
            input,
            ended: watch::Sender::new(None),
            closed: watch::Sender::new(false),
            threads: Mutex::default(),
            settings,
        });
        // As it opened; every change after is said as it is told
        // (`Picture::tell_sign`).
        crate::awake::blanked(key, monitors.privacy_on() || monitors.one_screen_on());
        picture.wants.pixels.store(pixels, Ordering::Relaxed);
        let (viewer, steering) = picture.seat(asking, pixels);
        // A screen made for a viewer never follows a guest's.
        if viewer.guest.is_none() {
            picture.lock_planning().owner = Some(viewer.id);
        }
        picture.lock_viewers().push(viewer.clone());
        picture.judge_guests();
        picture.merge();

        let mut threads = vec![input_thread];
        {
            let picture = picture.clone();
            let plan = opened.plan;
            let (capture, encoder) = (opened.capture, opened.encoder);
            threads.push(
                std::thread::Builder::new()
                    .name("capture".into())
                    .spawn(move || {
                        // A panic here would leave the picture open with
                        // nothing captured: it ends the picture instead, so
                        // its viewers are told and the next opens afresh.
                        let looped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            frames::capture_loop(capture, encoder, plan, &picture)
                        }));
                        let ended = match looped {
                            Ok(Ok(())) => return,
                            Ok(Err(e)) => frames::ended_for(e),
                            Err(panic) => {
                                crate::display::made::set(picture.key, None);
                                let why = panic
                                    .downcast_ref::<&str>()
                                    .map(|s| s.to_string())
                                    .or_else(|| panic.downcast_ref::<String>().cloned())
                                    .unwrap_or_default();
                                tracing::error!("the picture ended: capture failed: {why}");
                                Ended::Failed {
                                    reason: "the computer stopped sharing its screen: its \
                                             capture failed. Connect again to start it afresh"
                                        .to_owned(),
                                }
                            }
                        };
                        picture.end(ended);
                    })
                    .context("cannot start the capture thread")?,
            );
        }
        // The pointer's shape goes to every viewer whenever it changes,
        // and on a host started with the computer, which screen it shows.
        // Losing this job costs the remote cursor shape, and there the
        // word that the screen is the desktop, so guests get nothing
        // (`gate`); its failure is logged and the picture goes on.
        {
            let picture = picture.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("cursor".into())
                    .spawn(move || {
                        let watched = Pointer::for_screen(&picture.settings.screen).and_then(|w| {
                            w.watch(&picture.stop, |said| picture.pointer_said(said))
                        });
                        if let Err(e) = watched {
                            tracing::warn!("the pointer's shape will not be sent: {e:#}");
                        }
                    })
                    .context("cannot start the cursor thread")?,
            );
        }
        // And where it is, to every viewer that is not the one moving it.
        {
            let picture = picture.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("pointer".into())
                    .spawn(move || place::tell(&picture))
                    .context("cannot start the pointer thread")?,
            );
        }
        *picture.threads.lock().unwrap_or_else(|e| e.into_inner()) = threads;
        // Input that fails for good ends the picture, as capture does.
        {
            let picture = picture.clone();
            tokio::spawn(async move {
                let mut closed = picture.closed.subscribe();
                tokio::select! {
                    Ok(e) = input_failed => {
                        picture.end(frames::ended_for(e.context("injecting input")));
                    }
                    _ = closed.wait_for(|closed| *closed) => {}
                }
            });
        }
        Ok(Joined {
            picture,
            viewer,
            steering,
            made,
            fps,
            bitrate_kbps: kbps,
            monitors,
            opened: true,
        })
    }

    /// Lets another device view the picture as it is: never into a
    /// picture that is not its to view ([`admits`]).
    fn admit(self: &Arc<Self>, asking: Asking) -> Result<Joined, Refused> {
        if !admits(self.second, asking.peer, asking.second) {
            tracing::error!(
                "refused to show {} a picture that is not its own: a second screen's picture is \
                 only its device's, and a second screen never joins the computer's own",
                shown_name(&asking.name)
            );
            return Err(Refused(
                "it was about to show this device a screen that is not its own, and stopped. \
                 Connect again"
                    .to_owned(),
            ));
        }
        let mut planning = self.lock_planning();
        let made = self.made();
        let pixels = self.wants.pixels.load(Ordering::Relaxed);
        let mut viewers = self.lock_viewers();
        // Who may view is decided where sessions are admitted
        // (`crate::viewing`), which counts devices; here a device that
        // reconnected may be listed twice for a moment, its old session
        // on its way out. This bound only keeps the list from growing
        // without one.
        if viewers.len() >= MAX_VIEWERS * 2 {
            return Err(Refused(format!(
                "{MAX_VIEWERS} devices have this computer open already"
            )));
        }
        let (viewer, steering) = self.seat(asking, pixels);
        viewers.push(viewer.clone());
        let mut format = planning.switcher.current();
        let decodes = viewer.offer.decodes(format);
        if !viewer.offer.takes(format, |codec| planning.makes(codec)) {
            // The picture is in a format this device does not decode, or
            // not in the codec it is set to. Where a second encode can be
            // had it rides the low rung, in one it does and asked for, and
            // nothing changes for the others.
            let own = policy::rank(&self.ends(&planning, std::iter::once(&viewer)), Band::Tight);
            if self.low.usable() && !own.is_empty() {
                viewer.aim.store(LOW, Ordering::Relaxed);
                let low = self.ends(&planning, viewers.iter().filter(|v| v.aim() == LOW));
                let to = policy::rank(&low, Band::Tight)
                    .first()
                    .copied()
                    .unwrap_or(own[0]);
                let why = if decodes {
                    format!("is set to {}", to.codec.label())
                } else {
                    format!("does not decode {format}")
                };
                tracing::info!(
                    "{} {why}: it gets a second encode of the picture, in {to}",
                    listed_name(&viewer)
                );
                format = to;
            } else if decodes {
                // Set to a codec the picture is not in, with no second
                // encode to be had: it shares the picture, and is told
                // why (`codec_note`).
            } else {
                // One picture for everyone: what all of them decode, this
                // device included. Every viewer and every encoder has
                // H.264 in 4:2:0, so nothing in common is a host set to
                // one codec this device does not decode.
                let ends = self.ends(&planning, viewers.iter());
                if policy::rank(&ends, planning.switcher.band()).is_empty() {
                    viewers.pop();
                    // A guest is told nothing of who else is here.
                    if viewer.guest.is_some() {
                        return Err(Refused(
                            "no video format this computer makes for its viewers now is one \
                             this device decodes"
                                .to_owned(),
                        ));
                    }
                    let others = names(viewers.iter().map(|v| v.name.as_str()));
                    return Err(Refused(format!(
                        "this computer is open on {others}, and no video format it makes is one \
                         both that and this device decode"
                    )));
                }
                planning.switcher.set_ends(ends);
                // Whom the format is chosen for is looked at afresh.
                planning.company.clear();
                if let Some(to) = planning.switcher.choose_again() {
                    tracing::info!(
                        "changing the stream from {format} to {to} at the next keyframe: {} \
                         does not decode {format}",
                        shown_name(&viewer.name)
                    );
                    self.wants
                        .format_wanted
                        .store(policy::pack(to), Ordering::Relaxed);
                    format = to;
                }
            }
        }
        // The size grows at once for a larger screen.
        let fit = fit_of(&viewers, made.source, &self.settings, self.shows_made());
        if fit != planning.fit {
            planning.fit = fit;
            self.new_fit.store(pack_fit(fit), Ordering::Relaxed);
        }
        planning.settle = None;
        let (fps, bitrate_kbps) = self.caps(&viewers);
        // Devices, not connections: one that reconnected is listed twice
        // until its old session has gone.
        let again = viewers
            .iter()
            .any(|v| v.device == viewer.device && v.id != viewer.id);
        let devices = viewers
            .iter()
            .enumerate()
            .filter(|(i, v)| !viewers[..*i].iter().any(|w| w.device == v.device))
            .count();
        drop(viewers);
        drop(planning);
        // What it may see of the picture, before its first frame.
        self.judge_guests();
        let name = shown_name(&viewer.name);
        match (self.second.is_some(), again) {
            (true, _) => tracing::info!(
                "{name}'s second screen has a new connection; the one before is on its way out"
            ),
            (false, true) => tracing::info!(
                "{name} connected again, its connection before on its way out: {devices} \
                 devices have the screen open"
            ),
            (false, false) => {
                tracing::info!("{name} joined: {devices} devices have the screen open")
            }
        }
        // Its first picture: a keyframe of the rung it is to ride, which
        // serves everyone there.
        self.wake_for(&viewer);
        self.merge();
        self.room.made();
        self.here.send_modify(|n| *n += 1);
        let sent = match fit {
            Some(limit) => crate::platform::fit_within(made.source, limit),
            None => (made.source.0 & !1, made.source.1 & !1),
        };
        Ok(Joined {
            picture: self.clone(),
            viewer,
            steering,
            made: Made {
                format,
                sent,
                ..made
            },
            fps,
            bitrate_kbps,
            monitors: self.monitors.borrow().clone(),
            opened: false,
        })
    }

    /// Whether the picture is kept a moment for `viewer`, the last to
    /// leave it ([`WARM_FOR`]): not for a guest, not when the picture
    /// failed, and not when a screen made for the viewer would stay after
    /// it chose to leave (a made screen goes when its session ends, and
    /// waits only for a connection that dropped).
    fn keeps_for(&self, viewer: &Viewer, how: Leaving) -> bool {
        viewer.guest.is_none()
            && self.ended.borrow().is_none()
            && (how != Leaving::Closed || self.monitors.borrow().shown != Shown::Fitted)
    }

    /// Nobody views the picture now, and it is kept for a device that may
    /// come back. The privacy screen ends as a session's end ends it, so
    /// the computer's own monitors come back at once, unless the device
    /// said it was connecting again at once.
    fn went_warm(&self, how: Leaving) {
        if how != Leaving::Back && self.monitors.borrow().privacy_on() {
            self.new_privacy.store(2, Ordering::Relaxed);
            self.asked_by.lock().unwrap_or_else(|e| e.into_inner()).1 = None;
        }
        // One Screen too, whoever asked and however they left: nobody may
        // come back to a computer with its monitors off. A device that
        // comes back asks again.
        if how != Leaving::Back && self.monitors.borrow().one_screen_on() {
            *self.one_sized_for.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.put_one(None);
        }
        // The capture thread stops waiting for room, and waits for a
        // viewer instead.
        self.room.made();
    }

    /// The device the picture was kept for came back (a second screen's
    /// also while its old connection is on its way out): it views the
    /// picture as it was, with what it asks for now applied as a device
    /// that opens the picture has it applied (`frames::open`).
    fn rejoin(self: &Arc<Self>, asking: Asking) -> Result<Joined, Refused> {
        let device = asking.peer;
        let (show, privacy, upright) = (asking.show.clone(), asking.privacy, asking.upright);
        let join = asking.join.filter(|_| !asking.join_soft);
        let joined = self.admit(asking)?;
        let viewer = &joined.viewer;
        self.lock_planning().owner = Some(viewer.id);
        let (shown, joins, private) = {
            let list = self.monitors.borrow();
            (
                list.shown.clone(),
                list.join.as_ref().and_then(|j| j.now),
                list.privacy_on(),
            )
        };
        if let Some(how) = join.filter(|how| joins != Some(*how)) {
            self.set_join(how);
        }
        match show {
            Some(show) if show != shown => self.choose(viewer, device, show),
            // A screen made for it follows its screen, as it is now: held
            // upright, as it opens (`frames::open`).
            _ if shown == Shown::Fitted => {
                if let Some(screen) = viewer.screen() {
                    let (w, h) = (screen.width, screen.height);
                    let (w, h) = if upright {
                        (w.min(h), w.max(h))
                    } else {
                        (w, h)
                    };
                    self.new_screen
                        .store(frames::pack_display(w, h, screen.scale), Ordering::Relaxed);
                }
            }
            _ => {}
        }
        // The privacy screen as asked. Asked as it stands, it is left alone
        // (setting it again shows the monitors for a moment), and a change
        // on its way since the device left is called off.
        if privacy == private {
            if self.new_privacy.swap(0, Ordering::Relaxed) != 0 {
                self.note_asked(device, None, Some(privacy));
            }
        } else {
            self.set_privacy(device, privacy);
        }
        Ok(joined)
    }

    /// Whether nobody views the picture: it is kept for a device that may
    /// come back.
    fn nobody_viewing(&self) -> bool {
        self.lock_viewers().is_empty()
    }

    /// Waits, while nobody views the picture, until someone does, it stops,
    /// the privacy screen is to change, or a quarter of a second passes:
    /// the capture thread then looks again at what changed meanwhile (the
    /// privacy screen ending as its viewer left, above all).
    fn wait_for_viewer(&self) {
        let idle = || {
            self.nobody_viewing()
                && !self.stop.load(Ordering::Relaxed)
                && self.new_privacy.load(Ordering::Relaxed) == 0
                && !self.one_news.load(Ordering::Relaxed)
        };
        if !idle() {
            return;
        }
        self.room.waiting.store(true, Ordering::Release);
        let held = self.room.lock.lock().unwrap_or_else(|e| e.into_inner());
        if idle() {
            let _ = self
                .room
                .freed
                .wait_timeout(held, Duration::from_millis(250));
        }
        self.room.waiting.store(false, Ordering::Release);
    }

    /// `viewer` starts to want pictures: the display wakes, and then the
    /// viewer starts from a keyframe of what it shows. Until then it is
    /// handed nothing, as with its link out, so that its first picture is
    /// never the black of a display on its way back.
    fn wake_for(self: &Arc<Self>, viewer: &Arc<Viewer>) {
        viewer.down.store(true, Ordering::Relaxed);
        let woken = self.awake.wanted(false);
        let (picture, viewer) = (self.clone(), viewer.clone());
        tokio::spawn(async move {
            let _ = tokio::time::timeout(crate::awake::LONGEST, woken).await;
            if !viewer.hidden.load(Ordering::Relaxed) {
                viewer.start_again(&picture);
            }
        });
    }

    /// Lets the display sleep once no viewer wants pictures.
    fn let_sleep(&self) {
        if !self
            .lock_viewers()
            .iter()
            .any(|v| !v.hidden.load(Ordering::Relaxed))
        {
            self.awake.unwanted();
        }
    }

    /// Takes `viewer` off the list. Returns whether nobody is left.
    fn remove(&self, viewer: &Arc<Viewer>) -> bool {
        let empty = {
            let mut planning = self.lock_planning();
            let mut viewers = self.lock_viewers();
            let before = viewers.len();
            viewers.retain(|v| v.id != viewer.id);
            if viewers.len() == before {
                return viewers.is_empty();
            }
            if planning.owner == Some(viewer.id) {
                planning.owner = None;
            }
            planning.settle = (!viewers.is_empty()).then(|| Instant::now() + SETTLE);
            if !viewers.is_empty() {
                tracing::info!(
                    "{} left: the screen is still open on {}",
                    shown_name(&viewer.name),
                    names(viewers.iter().map(|v| v.name.as_str()))
                );
            }
            viewers.is_empty()
        };
        // Whatever it held down is let go, and nothing else.
        let _ = self.input.send(InputJob::Gone(viewer.id));
        if viewer.draws_pointer.load(Ordering::Relaxed) {
            self.pointer_asked.fetch_add(1, Ordering::Relaxed);
        }
        // With the owner's devices gone, the picture may go to a guest's
        // own screen.
        if !empty {
            self.judge_guests();
        }
        self.merge();
        self.room.made();
        self.let_sleep();
        self.here.send_modify(|n| *n += 1);
        empty
    }

    /// Stops the picture's threads and waits for them to let go of the
    /// screen and the encoder. Closed twice (its last viewer left as the
    /// host stopped), the second waits for the first.
    async fn close(self: Arc<Self>) {
        if self.stop.swap(true, Ordering::Relaxed) {
            self.wait_closed().await;
            return;
        }
        if self.second.is_none() {
            crate::display::join::picture_closed();
            crate::guests::picture_closed();
        }
        crate::connected::screens_doing(self.key, None, None);
        self.room.made();
        let threads = std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner()));
        // The input thread wakes for a job, and stops at it.
        let _ = self
            .input
            .send(InputJob::Area(*self.lock_area(), Vec::new()));
        let joined = tokio::task::spawn_blocking(move || {
            for thread in threads {
                let _ = thread.join();
            }
        })
        .await;
        if joined.is_err() {
            tracing::warn!("a thread of the picture panicked as it stopped");
        }
        // Said last by the capture thread, which has ended.
        crate::awake::blanked(self.key, false);
        self.closed.send_replace(true);
    }

    fn lock_area(&self) -> MutexGuard<'_, DesktopArea> {
        self.shown_area.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn wait_closed(&self) {
        let mut closed = self.closed.subscribe();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// The picture failed: every session ends, saying why.
    fn end(&self, ended: Ended) {
        self.ended.send_if_modified(|now| {
            if now.is_some() {
                return false;
            }
            *now = Some(ended);
            true
        });
    }

    /// Resolves when the picture failed, with how.
    pub async fn ended(&self) -> Ended {
        let mut ended = self.ended.subscribe();
        match ended.wait_for(Option::is_some).await {
            Ok(ended) => ended.clone().expect("checked"),
            // The picture itself is gone, which only a session that
            // outlived it could see.
            Err(_) => Ended::Failed {
                reason: "the computer stopped sharing its screen".to_owned(),
            },
        }
    }

    /// A rider of `rung` needs a keyframe: one is made for everyone who
    /// asked, no sooner than [`KEY_EVERY`] after the rung's last.
    fn ask_key(&self, rung: u8) {
        match rung {
            LOW => self.low.want_key.store(true, Ordering::Relaxed),
            _ => self.want_key.store(true, Ordering::Relaxed),
        }
        self.room.made();
    }

    fn recover_slot(&self, rung: u8) -> &AtomicU64 {
        match rung {
            LOW => &self.low.want_recover,
            _ => &self.want_recover,
        }
    }

    /// A rider of `rung` has nothing from frame `from` on: the rung's next
    /// frame refers only to frames before the earliest such frame asked
    /// for, which answers everyone who asked. `key_if_not`: a keyframe
    /// answers where the encoder cannot.
    fn ask_recovery(&self, rung: u8, from: u32, key_if_not: bool) {
        let key = if key_if_not { KEY_IF_NOT } else { 0 };
        let _ = self
            .recover_slot(rung)
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
                let earlier = held & ASKED != 0 && is_before(held as u32, from);
                let start = if earlier { held as u32 } else { from };
                Some(ASKED | (held & KEY_IF_NOT) | key | start as u64)
            });
        self.room.made();
    }

    /// The frame `rung`'s next frame must skip from, when a rider asked,
    /// and whether a keyframe answers where a recovery frame cannot; taken
    /// by the capture thread.
    pub fn take_recovery(&self, rung: u8) -> Option<(u32, bool)> {
        let slot = self.recover_slot(rung);
        if slot.load(Ordering::Relaxed) == 0 {
            return None;
        }
        match slot.swap(0, Ordering::Relaxed) {
            0 => None,
            held => Some((held as u32, held & KEY_IF_NOT != 0)),
        }
    }

    /// Whether `rung`'s encoder is expected to answer a recovery request
    /// with a recovery frame.
    fn answers_recovery(&self, rung: u8) -> bool {
        self.answers[rung.min(LOW) as usize].load(Ordering::Relaxed)
    }

    /// The capture thread took a recovery request for `rung` and `made` a
    /// recovery frame of it, or could not. `answered`: something answers
    /// it all the same (a keyframe); otherwise the riders that were
    /// waiting for one are sent what they ask to have sent again.
    pub fn recovery_taken(&self, rung: u8, made: bool, answered: bool) {
        self.answers[rung.min(LOW) as usize].store(made, Ordering::Relaxed);
        if made || answered {
            return;
        }
        for viewer in self.lock_viewers().iter() {
            if viewer.rung() == rung {
                viewer.not_superseded();
            }
        }
    }

    /// Whether a rider of `rung` waits for a recovery frame.
    pub fn recovery_wanted(&self, rung: u8) -> bool {
        self.recover_slot(rung).load(Ordering::Relaxed) != 0
    }

    /// The newest frame of `rung` that every rider whose link works has
    /// handed its decoder, as their receiver reports say: what an encoder
    /// that refers back to acknowledged frames may use. `None` while one of
    /// them has said nothing of this rung.
    pub fn decoded_by_all(&self, rung: u8) -> Option<u32> {
        let mut all: Option<u32> = None;
        for viewer in self.lock_viewers().iter() {
            if viewer.rung() != rung || !viewer.votes() || viewer.resync.load(Ordering::Relaxed) {
                continue;
            }
            let decoded = viewer.decoded_of(rung as u16)?;
            all = Some(all.map_or(decoded, |a| if is_before(decoded, a) { decoded } else { a }));
        }
        all
    }

    /// `viewer` needs a keyframe: it asked for one, fell too far behind,
    /// or starts again after its link was out. It is made on the rung the
    /// viewer is to ride, for everyone there who asked.
    ///
    /// A guest's is never made on a rung one of the owner's devices rides
    /// at the owner's cost: on the main rung the guest is moved to the
    /// low one instead and gets its keyframe there, and on a low rung it
    /// shares with one of the owner's devices a guest gets one every two
    /// seconds at most. Where no second encode can be had, a guest's
    /// keyframe is everyone's, as it was.
    pub fn needs_key(&self, viewer: &Viewer) {
        let aim = viewer.aim();
        if viewer.guest.is_some() && self.owners_here.load(Ordering::Relaxed) {
            if aim == MAIN && self.low.usable() {
                // Placed at the next look, a tenth of a second away at
                // most (`merge`), which asks for the keyframe it moves at.
                viewer.lock_standing().down_until = Some(Instant::now() + rungs::GUEST_DOWN_FOR);
                return;
            }
            if aim == LOW && self.low.owners.load(Ordering::Relaxed) && !self.low.guest_key() {
                return;
            }
        }
        self.ask_key(aim);
    }

    /// What the capture thread reads of `rung`.
    fn wants_of(&self, rung: u8) -> &Wants {
        match rung {
            LOW => &self.low.wants,
            _ => &self.wants,
        }
    }

    /// The watch on the picture `viewer` is owed: its rung's.
    pub fn watch_of(&self, viewer: &Viewer) -> &steer::PictureWatch {
        &self.wants_of(viewer.rung()).picture
    }

    /// What the capture thread says of the frames `viewer` is sent: its
    /// rung's, as its steering reads them once a tick.
    pub fn made_for(&self, viewer: &Viewer) -> steer::Made {
        let rung = viewer.rung();
        let wants = self.wants_of(rung);
        steer::Made {
            rung,
            pixels: wants.picture.pixels(),
            busy_us: wants.picture.busy_us.load(Ordering::Relaxed),
            busy_frames: wants.picture.busy_frames.load(Ordering::Relaxed),
        }
    }

    /// The capture thread could not open the low rung, or its encoder
    /// stopped: every device shares the one picture, as before there was
    /// a second, until it is tried again.
    fn low_refused(&self, why: &str) {
        let again = self.low.refuse();
        tracing::warn!(
            "no second encode ({why}): every device shares one picture, as the slowest of them \
             can take it, in a format all of them decode, and a second is tried again in {} min",
            again.as_secs() / 60
        );
        // Everyone is to ride the main rung, now: `merge` asks for the
        // keyframe those that rode the low one move back at. One that was
        // on its way there, and took nothing more of the main rung while
        // the keyframe it never got was made, starts again at one too.
        self.merge();
        let waiting = self.lock_viewers().iter().any(|v| {
            v.rung() == MAIN && v.resync.load(Ordering::Relaxed) && !v.down.load(Ordering::Relaxed)
        });
        if waiting {
            self.ask_key(MAIN);
        }
    }

    /// Hands a viewer's events to the input thread.
    pub fn input(&self, job: InputJob) -> bool {
        self.input.send(job).is_ok()
    }

    /// A viewer's session is ending. `lost` when its connection dropped,
    /// rather than the viewer choosing to leave: if it was the last, the
    /// screen made for it waits a moment for it ([`crate::display::kept`]).
    /// A guest's never does.
    pub fn note_leaving(&self, viewer: &Viewer, device: Fingerprint, lost: bool) {
        *self.lost.lock().unwrap_or_else(|e| e.into_inner()) =
            (lost && viewer.guest.is_none()).then_some(device);
    }

    /// The device whose connection dropped as the picture closed.
    pub fn lost_device(&self) -> Option<Fingerprint> {
        *self.lost.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Which device asked for the made screen or the privacy screen, as
    /// the sign says while they stand.
    fn note_asked(&self, device: Fingerprint, fitted: Option<bool>, privacy: Option<bool>) {
        let mut by = self.asked_by.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(fitted) = fitted {
            by.0 = fitted.then_some(device);
        }
        if let Some(privacy) = privacy {
            by.1 = privacy.then_some(device);
        }
    }

    /// Tells the sign what stands of what was asked, from the host's own
    /// list.
    pub fn tell_sign(&self, list: &Monitors) {
        // Monitors that are off because a viewer asked are not asleep.
        crate::awake::blanked(self.key, list.privacy_on() || list.one_screen_on());
        let by = *self.asked_by.lock().unwrap_or_else(|e| e.into_inner());
        let how = match list.join.as_ref().and_then(|j| j.now) {
            Some(pace_protocol::monitor::Join::Main) => pace_sign::Added::Main {
                moves: pace_protocol::monitor::main_screen_moves(std::env::consts::OS),
            },
            _ => pace_sign::Added::Beside,
        };
        crate::connected::screens_doing(
            self.key,
            by.0.filter(|_| list.shown == Shown::Fitted)
                .map(|device| (device, how)),
            by.1.filter(|_| list.privacy_on()),
        );
    }

    /// The monitors as this picture's viewers are told them
    /// ([`listed`]).
    pub fn listed(&self, list: Monitors) -> Monitors {
        listed(self.key, self.second.is_some(), list)
    }

    /// Says which screen this picture's capture has made (`id`, as the
    /// system lists it), so every other picture leaves it be and names it
    /// for the device: the one it follows, else the first here.
    pub fn note_made_screen(&self, id: Option<String>) {
        let device = id.map(|id| {
            let owner = self.lock_planning().owner;
            let viewers = self.lock_viewers();
            let name = viewers
                .iter()
                .find(|v| Some(v.id) == owner)
                .or_else(|| viewers.first())
                .map_or_else(String::new, |v| shown_name(&v.name).to_owned());
            (id, name)
        });
        crate::display::made::set(self.key, device);
    }

    /// A viewer chose what to show: the last choice wins. One that
    /// chooses a screen made for it has that screen follow its own.
    pub fn choose(&self, viewer: &Viewer, device: Fingerprint, show: Shown) {
        self.note_asked(device, Some(show == Shown::Fitted), None);
        if show == Shown::Fitted
            && let Some(screen) = viewer.screen()
        {
            self.lock_planning().owner = Some(viewer.id);
            self.new_screen.store(
                frames::pack_display(screen.width, screen.height, screen.scale),
                Ordering::Relaxed,
            );
        }
        self.choice.put(show);
    }

    /// A viewer turned the privacy screen on or off: the last word wins.
    /// Not a second screen's: the computer's monitors are not its to blank.
    pub fn set_privacy(&self, device: Fingerprint, on: bool) {
        if self.second.is_some() {
            return;
        }
        self.note_asked(device, None, Some(on));
        self.new_privacy
            .store(if on { 1 } else { 2 }, Ordering::Relaxed);
    }

    /// A viewer turned One Screen on or off: the last word wins. `sized`
    /// takes its own screen's shape for the one kept.
    pub fn set_one_screen(&self, viewer: &Viewer, device: Fingerprint, on: bool, sized: bool) {
        // A second screen leaves the computer's monitors on.
        if self.second.is_some() {
            return;
        }
        *self.one_by.lock().unwrap_or_else(|e| e.into_inner()) = on.then_some(device);
        *self.one_sized_for.lock().unwrap_or_else(|e| e.into_inner()) = (on && sized)
            .then(|| viewer.screen().map(|s| (viewer.id, s)))
            .flatten()
            .or((on && sized).then_some((
                viewer.id,
                ViewerScreen {
                    width: 0,
                    height: 0,
                    scale: 100,
                },
            )));
        let want = on.then(|| crate::display::one::Want {
            sized: sized
                .then(|| viewer.screen().map(|s| (s.width, s.height)))
                .flatten(),
            keep: None,
        });
        self.put_one(want);
    }

    fn put_one(&self, want: Option<crate::display::one::Want>) {
        *self.new_one.lock().unwrap_or_else(|e| e.into_inner()) = Some(want);
        self.one_news.store(true, Ordering::Release);
    }

    /// A device's session ended while others stay: One Screen ends with
    /// the device that asked for it, unless it is coming straight back.
    pub fn left(&self, device: Fingerprint, how: Leaving) {
        let mut by = self.one_by.lock().unwrap_or_else(|e| e.into_inner());
        if how != Leaving::Back && *by == Some(device) {
            *by = None;
            drop(by);
            *self.one_sized_for.lock().unwrap_or_else(|e| e.into_inner()) = None;
            self.put_one(None);
        }
    }

    /// The last word on One Screen since the capture thread looked.
    pub fn take_one(&self) -> Option<Option<crate::display::one::Want>> {
        if !self.one_news.swap(false, Ordering::Acquire) {
            return None;
        }
        self.new_one
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// A viewer asks whether someone is using the computer.
    pub fn ask_someone_here(&self) -> tokio::sync::oneshot::Receiver<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.someone_asks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(tx);
        self.someone_asked.store(true, Ordering::Relaxed);
        rx
    }

    /// A viewer said how a made screen joins the desktop: the last word
    /// wins.
    pub fn set_join(&self, how: pace_protocol::monitor::Join) {
        let word = match how {
            pace_protocol::monitor::Join::Main => 1,
            pace_protocol::monitor::Join::Beside => 2,
        };
        self.new_join.store(word, Ordering::Relaxed);
    }

    /// A viewer's screen changed size: the picture fits the largest
    /// screen any viewer has, and a screen made for this viewer takes its
    /// new size.
    pub fn display_changed(&self, viewer: &Viewer, screen: ViewerScreen) {
        let packed = frames::pack_display(screen.width, screen.height, screen.scale);
        viewer.display.store(packed, Ordering::Relaxed);
        // One Screen sized to this viewer's screen takes its new shape (or
        // its first, when it was asked before the screen said its size).
        {
            let mut sized = self.one_sized_for.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((id, was)) = sized.as_mut()
                && *id == viewer.id
                && (was.width, was.height) != (screen.width, screen.height)
            {
                *was = screen;
                self.put_one(Some(crate::display::one::Want {
                    sized: Some((screen.width, screen.height)),
                    keep: None,
                }));
            }
        }
        let mut planning = self.lock_planning();
        let viewers = self.lock_viewers();
        let fit = fit_of(
            &viewers,
            self.made().source,
            &self.settings,
            self.shows_made(),
        );
        // A screen made for a viewer follows the one that asked for it,
        // or, once that one has left, whoever of the owner's devices says
        // its size next: never a guest.
        if viewer.guest.is_none() && planning.owner.is_none_or(|owner| owner == viewer.id) {
            planning.owner = Some(viewer.id);
            self.new_screen.store(packed, Ordering::Relaxed);
        }
        if fit != planning.fit {
            planning.fit = fit;
            self.new_fit.store(pack_fit(fit), Ordering::Relaxed);
        }
    }

    /// The window or tab a viewer draws the picture in changed size: the
    /// picture fits the most any viewer shows, as for a new screen size,
    /// with the encoder changed at the next keyframe if its size changes.
    pub fn view_changed(&self, viewer: &Viewer, view: [u32; 2]) {
        tracing::info!(
            "{} draws the picture in {}x{} now",
            shown_name(&viewer.name),
            view[0],
            view[1]
        );
        viewer
            .view
            .store(frames::pack_view(Some(view)), Ordering::Relaxed);
        let mut planning = self.lock_planning();
        let viewers = self.lock_viewers();
        let fit = fit_of(
            &viewers,
            self.made().source,
            &self.settings,
            self.shows_made(),
        );
        if fit != planning.fit {
            planning.fit = fit;
            self.new_fit.store(pack_fit(fit), Ordering::Relaxed);
        }
    }

    /// A viewer chose another picture preset (`Control::Preset`): its
    /// steering takes the new frame rate, cap and what gives way at its
    /// next tick, and the picture is fitted again, since above 60 frames a
    /// second it is held to a smaller size (`frames::size_limit`). A new
    /// size changes the encoder at the next keyframe, as a new screen size
    /// does; the session goes on.
    pub fn asked(
        &self,
        viewer: &Viewer,
        max_fps: u32,
        bitrate_kbps: u32,
        gives_up: GivesUp,
        delay_first: bool,
    ) {
        viewer.set_asked(max_fps, bitrate_kbps, gives_up, delay_first);
        let fps = max_fps.clamp(1, self.settings.max_fps);
        let cap = self.cap_of(viewer);
        viewer.cap_kbps.store(cap, Ordering::Relaxed);
        // Said whatever it changes: Games and Balanced on a phone differ in
        // the ceiling alone, and a log that leaves that out cannot say which
        // one a session was in.
        tracing::info!(
            "{} chose another picture preset: up to {fps} fps and {cap} kb/s, giving up the {} \
             first{}",
            shown_name(&viewer.name),
            match gives_up {
                GivesUp::FrameRate => "frame rate",
                GivesUp::Size => "size",
            },
            if delay_first {
                ", and detail for delay"
            } else {
                ""
            }
        );
        viewer.knobs.ask(steer::Asked {
            cap_kbps: cap,
            floor_kbps: self.settings.min_bitrate_kbps.min(cap),
            max_fps: fps,
            gives_up,
            delay_first,
        });
        {
            let mut planning = self.lock_planning();
            let viewers = self.lock_viewers();
            let fit = fit_of(
                &viewers,
                self.made().source,
                &self.settings,
                self.shows_made(),
            );
            if fit != planning.fit {
                planning.fit = fit;
                self.new_fit.store(pack_fit(fit), Ordering::Relaxed);
            }
            // What the format is chosen from is read again: a picture in
            // motion favors other codecs.
            planning.company.clear();
        }
        self.merge();
    }

    /// Looks at who rides which rung, and puts each rung's riders' knobs
    /// together for the capture thread: a rung's bitrate, frame rate and
    /// size are the lowest any of its riders whose link works calls for.
    /// Called after each viewer's steering tick, and when a viewer joins
    /// or leaves.
    pub fn merge(&self) {
        let mut planning = self.lock_planning();
        let viewers = self.lock_viewers();
        if viewers.is_empty() {
            return;
        }
        let now = Instant::now();
        let usable = self.low.usable();
        let owners = viewers.iter().any(|v| v.guest.is_none());
        self.owners_here.store(owners, Ordering::Relaxed);
        // Whom the picture is made for: the owner's devices, and guests
        // only while none of them views. With one rung, everyone, as
        // before there were two.
        let leads = |v: &Arc<Viewer>| !usable || !owners || v.guest.is_none();

        // Who rides which rung (`rungs::lean`), once a link's word has
        // lasted.
        let format = planning.switcher.current();
        let makes = |codec| planning.makes(codec);
        let readings: Vec<Reading> = viewers
            .iter()
            .map(|v| v.reading(format, &makes, now))
            .collect();
        let leans = rungs::lean(&readings, usable);
        for ((viewer, reading), lean) in viewers.iter().zip(&readings).zip(leans) {
            self.stand(viewer, reading, lean, (usable, format), now);
        }

        // What each rung's format is chosen from: what those it is made
        // for decode.
        let company: Vec<u32> = viewers
            .iter()
            .filter(|v| leads(v) && v.aim() == MAIN)
            .map(|v| v.id)
            .collect();
        let low_company: Vec<u32> = viewers
            .iter()
            .filter(|v| v.aim() == LOW)
            .map(|v| v.id)
            .collect();
        // A change of the main rung's format, when this look calls for one.
        let mut change = None;
        if !company.is_empty() && company != planning.company {
            let among = || viewers.iter().filter(|v| company.contains(&v.id));
            let ends = self.ends(&planning, among());
            planning.switcher.set_ends(ends);
            planning.company.clone_from(&company);
            // One of them does not decode the format in use: the second
            // encode it rode is gone, and it shares the one picture, in a
            // format everyone on it decodes, as before there were two.
            let current = planning.switcher.current();
            if !among().all(|v| v.offer.decodes(current))
                && let Some(to) = planning.switcher.choose_again()
            {
                let why = "a device that shares the picture now does not decode the one in use";
                change = Some((to, why.to_owned()));
            }
        }
        if low_company != planning.low_company {
            if !low_company.is_empty() {
                let ends = self.ends(&planning, viewers.iter().filter(|v| v.aim() == LOW));
                self.low.set_formats(policy::rank(&ends, Band::Tight));
            }
            planning.low_company.clone_from(&low_company);
        }
        // On a low rung one of the owner's devices rides, a guest has no
        // more say than on the main one.
        let low_owners = viewers.iter().any(|v| v.guest.is_none() && v.aim() == LOW);
        self.low.owners.store(low_owners, Ordering::Relaxed);

        self.follow_ceilings(&viewers);
        put_together(
            &self.wants,
            viewers.iter().filter(|v| leads(v) && v.aim() == MAIN),
        );
        // One device that shows H.264 at once only in Constrained Baseline
        // has it made so for everyone, on either rung: a profile every
        // decoder takes. An empty list is a picture closing, or one kept
        // for a device to come back to, and changes nothing.
        if !viewers.is_empty() {
            self.wants.h264_baseline.store(
                viewers.iter().any(|v| v.offer.h264_baseline),
                Ordering::Relaxed,
            );
        }
        put_together(
            &self.low.wants,
            viewers
                .iter()
                .filter(|v| v.aim() == LOW && (!low_owners || v.guest.is_none())),
        );
        // Said last, so the capture thread opens the low rung at what its
        // riders call for.
        self.low
            .wanted
            .store(usable && !low_company.is_empty(), Ordering::Relaxed);

        // The main rung's format follows its riders' links' readings, as
        // far as the host's settings let the stream adapt: the slowest
        // link, the worst loss, and metered if any is.
        let riders = || viewers.iter().filter(|v| leads(v) && v.aim() == MAIN);
        let any_votes = riders().any(|v| v.votes());
        let voters = || riders().filter(move |v| !any_votes || v.votes());
        let refused = policy::unpack(self.wants.format_refused.swap(0, Ordering::Relaxed));
        if let Some(format) = refused {
            planning.switcher.refused(format);
        }
        if let Some(at) = planning.settle
            && now >= at
        {
            // A viewer left a while ago: the size and the format suit
            // whoever is still here.
            planning.settle = None;
            let fit = fit_of(
                &viewers,
                self.made().source,
                &self.settings,
                self.shows_made(),
            );
            if fit != planning.fit {
                planning.fit = fit;
                self.new_fit.store(pack_fit(fit), Ordering::Relaxed);
            }
            if planning.owner.is_none()
                && let Some(first) = viewers.iter().find(|v| v.guest.is_none())
                && let Some(screen) = first.screen()
            {
                planning.owner = Some(first.id);
                self.new_screen.store(
                    frames::pack_display(screen.width, screen.height, screen.scale),
                    Ordering::Relaxed,
                );
            }
            // A device set to a codec the picture left for one that has
            // gone gets it back, whether or not the stream adapts.
            let current = planning.switcher.current().codec;
            let unmet = viewers
                .iter()
                .any(|v| company.contains(&v.id) && v.offer.asked.is_some_and(|c| c != current));
            if (self.settings.adaptive || unmet)
                && !company.is_empty()
                && let Some(to) = planning.switcher.choose_again()
            {
                change = Some((to, "the devices viewing changed".to_owned()));
            }
        }
        if planning.settle.is_none()
            && !viewers
                .iter()
                .any(|v| leads(v) && v.offer.decodes(planning.switcher.current()))
        {
            // Nobody the main rung is made for decodes its format: those
            // who did have left, or the second encode the others rode is
            // gone. It is made for those who are here.
            let ends = self.ends(&planning, viewers.iter().filter(|v| leads(v)));
            planning.switcher.set_ends(ends);
            planning.company.clear();
            if let Some(to) = planning.switcher.choose_again() {
                change = Some((to, "no device viewing decodes the one in use".to_owned()));
            }
        }
        if self.settings.adaptive && change.is_none() {
            let sample = Sample {
                kbps: voters()
                    .map(|v| v.knobs.path_kbps.load(Ordering::Relaxed))
                    .min()
                    .unwrap_or(0),
                pixels: self.wants.pixels.load(Ordering::Relaxed),
                fps: voters()
                    .map(|v| v.max_fps().clamp(1, self.settings.max_fps))
                    .min()
                    .unwrap_or(1),
                loss: voters().map(|v| v.knobs.loss()).fold(0.0, f32::max),
                metered: voters().any(|v| v.knobs.metered.load(Ordering::Relaxed)),
            };
            // An outage says nothing about the path that comes back.
            if any_votes && let Some(switch) = planning.switcher.tick(now, sample) {
                change = Some((switch.format, switch.why));
            }
        }
        if let Some((format, why)) = change {
            tracing::info!("changing the stream to {format} at the next keyframe: {why}");
            self.wants
                .format_wanted
                .store(policy::pack(format), Ordering::Relaxed);
        }
    }

    /// Moves `viewer` toward the rung its reading calls for (`lean`) once
    /// that has lasted, and asks for the keyframe it moves at until it
    /// has moved. `main`: whether a second encode can be had, and the
    /// main rung's format.
    fn stand(
        &self,
        viewer: &Viewer,
        reading: &Reading,
        lean: u8,
        (usable, format): (bool, Format),
        now: Instant,
    ) {
        let mut standing = viewer.lock_standing();
        if lean == reading.aim {
            standing.leaning = None;
        } else {
            // No waiting for what is no matter of degree: a format it does
            // not decode, a guest's keyframe, no second encode to ride.
            let at_once = !usable || !reading.takes_main || reading.sent_down;
            let decodes = viewer.offer.decodes(format);
            let since = *standing.leaning.get_or_insert(now);
            let wait = match lean {
                LOW if reading.guest => rungs::GUEST_DOWN_AFTER,
                LOW => rungs::DOWN_AFTER,
                _ => rungs::UP_AFTER,
            };
            let rested = standing
                .moved
                .is_none_or(|at| now.duration_since(at) >= rungs::MOVE_EVERY);
            if at_once || (rested && now.duration_since(since) >= wait) {
                viewer.aim.store(lean, Ordering::Relaxed);
                // It hears what it is to decode there.
                self.upcoming.send_modify(|_| {});
                (standing.moved, standing.leaning, standing.asked) = (Some(now), None, None);
                let (name, mbps) = (listed_name(viewer), reading.kbps as f64 / 1000.0);
                match lean {
                    LOW if !decodes => tracing::info!(
                        "{name} gets a second encode of the picture: it does not decode {format}"
                    ),
                    LOW if !reading.takes_main => tracing::info!(
                        "{name} gets a second encode of the picture: it is set to {}, and the \
                         picture is {format}",
                        viewer.offer.asked.map_or("", Codec::label)
                    ),
                    LOW if reading.sent_down => tracing::info!(
                        "{name} gets a second encode of the picture: it asked for a keyframe, \
                         which a guest is given there"
                    ),
                    LOW if reading.decoder => tracing::info!(
                        "{name} gets a second encode of the picture: its decoder shows {} fps \
                         at {}% size, which would hold the others' picture down",
                        reading.fps,
                        reading.scale
                    ),
                    LOW => tracing::info!(
                        "{name} gets a second, smaller encode of the picture: its link calls \
                         for {mbps:.1} Mb/s, which would hold the others' picture down"
                    ),
                    _ if !usable => tracing::info!("{name} shares the one picture again"),
                    _ => tracing::info!(
                        "{name} gets the main picture again: its link calls for {mbps:.1} Mb/s"
                    ),
                }
            }
        }
        // Whether it can take a keyframe now: not while its link is out
        // (it asks when it is back), nor a guest that is sent no picture
        // just now.
        let takes = !viewer.down.load(Ordering::Relaxed)
            && !viewer.shut_out(self.blind.load(Ordering::Relaxed));
        if viewer.aim() != viewer.rung()
            && takes
            && standing
                .asked
                .is_none_or(|at| now.duration_since(at) >= rungs::ASK_AGAIN)
        {
            standing.asked = Some(now);
            self.ask_key(viewer.aim());
        }
        // A viewer that takes nothing until a keyframe of its own rung
        // (its chain there ended) is not left waiting if none comes:
        // whatever kept it from the one it was owed, another is asked
        // for.
        let waits = viewer.resync.load(Ordering::Relaxed) && viewer.aim() == viewer.rung() && takes;
        let overdue =
            waits && now.duration_since(*standing.owed.get_or_insert(now)) >= rungs::OWED_AFTER;
        if !waits || overdue {
            standing.owed = None;
        }
        drop(standing);
        if overdue {
            self.needs_key(viewer);
        }
    }

    /// The rate controller's state as `viewer` is told it, and the name
    /// of the device whose slower link holds its rung's picture down,
    /// when it is another one.
    pub fn state_for(&self, viewer: &Viewer) -> (RateState, Option<String>) {
        let mut state = viewer.knobs.state();
        let wants = self.wants_of(viewer.rung());
        let holder = wants.holder.load(Ordering::Relaxed);
        // A guest is told nothing of the other devices, their links
        // included.
        if holder == 0 || holder == viewer.id || viewer.guest.is_some() {
            return (state, None);
        }
        let own = (
            viewer.knobs.encoder_kbps.load(Ordering::Relaxed),
            state.fps,
            state.scale_percent as u32,
        );
        let all = (
            wants.encoder_kbps.load(Ordering::Relaxed),
            wants.fps.load(Ordering::Relaxed),
            wants.scale.load(Ordering::Relaxed),
        );
        // Held down only when what its rung gets is lower than this
        // viewer's own link calls for, by more than the two wander apart.
        let held = (all.0 as u64 * 10 < own.0 as u64 * 9) || all.1 < own.1 || all.2 < own.2;
        if !held {
            return (state, None);
        }
        let viewers = self.lock_viewers();
        // A device that has only just joined is not a slow one: its link
        // is still being measured, from a careful start.
        let Some(by) = viewers
            .iter()
            .find(|v| v.id == holder && v.joined.elapsed() >= MEASURED_AFTER)
        else {
            return (state, None);
        };
        state.target_kbps = by.knobs.target_kbps.load(Ordering::Relaxed);
        state.fps = all.1;
        state.scale_percent = all.2.min(100) as u8;
        state.reduced = true;
        state.decoder = by.knobs.decoder.load(Ordering::Relaxed);
        state.encoder = by.knobs.host.load(Ordering::Relaxed);
        (state, Some(listed_name(by)))
    }

    /// Why the picture `viewer` is sent is not in the codec its Video
    /// Codec setting asked for, in words for its person; `None` while it
    /// is, or it asked for none. A guest is told nothing of the other
    /// devices.
    pub fn codec_note(&self, viewer: &Viewer) -> Option<String> {
        let asked = viewer.offer.asked?;
        let rung = viewer.rung();
        let format = if rung == LOW {
            policy::unpack(self.low.made.load(Ordering::Relaxed))?
        } else {
            self.made().format
        };
        if format.codec == asked {
            return None;
        }
        let (name, sent) = (asked.label(), format.codec.label());
        // Read apart, never under the viewers' lock: `merge` takes the
        // planning's first.
        let made: Vec<Codec> = [Codec::Av1, Codec::Hevc, Codec::H264]
            .into_iter()
            .filter(|&c| self.lock_planning().makes(c))
            .collect();
        let makes = |codec| made.contains(&codec);
        if !makes(asked) {
            return Some(format!(
                "{name} is not used: this computer does not make it, so the picture is {sent}"
            ));
        }
        if viewer.guest.is_some() {
            return Some(format!(
                "{name} is not used while others watch: the picture is {sent}"
            ));
        }
        let viewers = self.lock_viewers();
        let others = || {
            viewers
                .iter()
                .filter(move |v| v.id != viewer.id && v.rung() == rung)
        };
        if let Some(other) = others().find(|v| !v.offer.codecs.contains(&asked)) {
            let takes: Vec<&str> = other
                .offer
                .codecs
                .iter()
                .filter(|&&c| makes(c))
                .map(|c| c.label())
                .collect();
            let takes = match takes.as_slice() {
                [one] => format!("only {one}"),
                [rest @ .., last] => format!("only {} and {last}", rest.join(", ")),
                [] => sent.to_owned(),
            };
            return Some(format!(
                "{name} is not used while {} watches: it takes {takes}",
                listed_name(other)
            ));
        }
        if let Some(other) = others().find(|v| v.offer.asked == Some(format.codec)) {
            return Some(format!(
                "{name} is not used while {} watches: it is set to {sent}",
                listed_name(other)
            ));
        }
        if others().next().is_none() {
            // Alone on it: a device that needed another codec has just
            // left, and the picture changes back once the others settle.
            return Some(format!(
                "{name} is used again in a moment: the picture is {sent} until then"
            ));
        }
        Some(format!(
            "{name} is not used just now: the picture is {sent}"
        ))
    }

    /// Who is viewing, as `viewer` is told it. One of the owner's
    /// devices is told everyone, and what each guest may do. A guest is
    /// told the guests, and that the owner is here when any of the
    /// owner's devices is: never which, or how many.
    pub fn viewers_for(&self, viewer: &Viewer) -> Control {
        let viewers = self.lock_viewers();
        // A connection of its own on its way out (it reconnected) is not
        // another device here.
        let viewers: Vec<&Arc<Viewer>> = viewers
            .iter()
            .filter(|v| v.id == viewer.id || v.device != viewer.device)
            .collect();
        let entry = |v: &Viewer, seat: bool| ViewerEntry {
            id: v.id,
            name: v.name.clone(),
            you: v.id == viewer.id,
            guest: v.guest.is_some(),
            seat: v.guest.as_ref().filter(|_| seat).map(|g| g.seat.seat()),
            screens: v.guest.as_ref().filter(|_| seat).map(|g| g.seat.screens()),
            unseen: v.unseen_why().filter(|_| seat),
        };
        let list = if viewer.guest.is_none() {
            viewers.iter().map(|v| entry(v, true)).collect()
        } else {
            let owner = viewers
                .iter()
                .any(|v| v.guest.is_none())
                .then(|| ViewerEntry {
                    id: 0,
                    name: String::new(),
                    you: false,
                    guest: false,
                    seat: None,
                    screens: None,
                    unseen: None,
                });
            owner
                .into_iter()
                .chain(
                    viewers
                        .iter()
                        .filter(|v| v.guest.is_some())
                        .map(|v| entry(v, false)),
                )
                .collect()
        };
        Control::Viewers { viewers: list }
    }

    /// The invite of the guest whose session is numbered `id`, and its
    /// name; `None` when `id` is not a guest's.
    pub fn guest_numbered(&self, id: u32) -> Option<(u32, String)> {
        self.lock_viewers()
            .iter()
            .find(|v| v.id == id)
            .and_then(|v| Some((v.guest.as_ref()?.invite, v.name.clone())))
    }

    /// Something every viewer is told of changed (a guest's seat): each
    /// session sends its viewer the list again.
    pub fn here_changed(&self) {
        self.here.send_modify(|n| *n += 1);
    }

    /// Judges again what each guest may see of the picture as it is now
    /// (`pace_network::guest::sees`): after the picture's monitors or
    /// what it shows changed, a viewer joined or left, or a guest's
    /// screens changed. The capture thread calls it before it hands out
    /// a frame of anything new, so no guest is sent a frame of a screen
    /// it may not see. With none of the owner's devices viewing, the
    /// picture then goes to a guest's own screen.
    pub fn judge_guests(&self) {
        // Taken before the viewers, which a session's lock order wants.
        let list = self.monitors.borrow().clone();
        let viewers = self.lock_viewers().clone();
        for viewer in &viewers {
            self.judge(viewer, &list);
        }
        self.follow_guests(&viewers, &list);
    }

    /// [`Picture::judge_guests`] for a guest whose screens changed since
    /// they were last judged: read once a frame, so it costs an atomic
    /// load per guest when nothing changed.
    pub(super) fn judge_rescoped(&self) {
        let changed = self.lock_viewers().iter().any(|v| {
            v.guest
                .as_ref()
                .is_some_and(|g| g.seat.screens_epoch() != v.screens_judged.load(Ordering::Acquire))
        });
        if changed {
            self.judge_guests();
        }
    }

    fn judge(&self, viewer: &Viewer, list: &Monitors) {
        let Some(guest) = &viewer.guest else {
            return;
        };
        // The count first: a change after it is judged again.
        viewer
            .screens_judged
            .store(guest.seat.screens_epoch(), Ordering::Release);
        let why = pace_network::guest::sees(&guest.seat.screens(), list).err();
        let unseen = why.is_some();
        let was = viewer.unseen.swap(unseen, Ordering::AcqRel);
        // The owner's devices are told why, as it changes: what they show
        // decides what this guest sees.
        let code = match why {
            None => 0,
            Some(pace_network::guest::Unseen::Gone) => 1,
            Some(pace_network::guest::Unseen::Elsewhere) => 2,
            Some(pace_network::guest::Unseen::OneScreen) => 3,
        };
        if viewer.unseen_why.swap(code, Ordering::AcqRel) != code {
            if let Some(guests) = crate::guests::get() {
                guests.invites.set_unseen(guest.invite, why);
            }
            self.here_changed();
        }
        if unseen && !was {
            tracing::info!(
                "{} is sent nothing: the picture shows a screen it may not see",
                listed_name(viewer)
            );
            // What it holds down comes up: nothing it pressed acts on a
            // screen it cannot see.
            let _ = self.input.send(InputJob::Release(viewer.id));
        } else if was && !unseen {
            tracing::info!(
                "{} is sent the picture: it shows a screen it may see",
                listed_name(viewer)
            );
            // It starts again at a keyframe, with the pointer's shape.
            self.needs_key(viewer);
            self.cursor.send_modify(|n| *n += 1);
        }
    }

    /// With none of the owner's devices viewing and no guest seeing the
    /// picture, it goes to the screen of the guest here longest that may
    /// see one monitor alone, when that monitor is there and not shown.
    fn follow_guests(&self, viewers: &[Arc<Viewer>], list: &Monitors) {
        if viewers.iter().any(|v| v.guest.is_none())
            || viewers.iter().any(|v| !v.unseen.load(Ordering::Acquire))
        {
            return;
        }
        let wanted = viewers.iter().find_map(|v| {
            let screens = v.guest.as_ref()?.seat.screens();
            let id = match &screens {
                pace_protocol::control::GuestScreens::Main => {
                    pace_network::guest::main_of(&list.monitors)?.id.clone()
                }
                other => other.monitor()?.to_owned(),
            };
            list.monitors.iter().any(|m| m.id == id).then_some(id)
        });
        let Some(id) = wanted else {
            return;
        };
        let shown = Shown::Monitor(id.clone());
        // Asked once for each thing shown: a capture that cannot show it
        // falls back, and is not asked again and again.
        let mut followed = self.followed.lock().unwrap_or_else(|e| e.into_inner());
        if list.shown != shown && followed.as_ref() != Some(&(id.clone(), list.shown.clone())) {
            tracing::info!("only guests are viewing: the picture goes to {id}, a guest's screen");
            *followed = Some((id, list.shown.clone()));
            self.choice.put(shown);
        }
    }

    /// The monitor list as `viewer` is told it: a guest of one monitor
    /// hears of that monitor alone (`pace_network::guest::told`).
    pub fn monitors_for(&self, viewer: &Viewer, list: &Monitors) -> Monitors {
        match &viewer.guest {
            Some(guest) => pace_network::guest::told(&guest.seat.screens(), list),
            None => list.clone(),
        }
    }

    /// One of the person's devices disconnects another: the session
    /// numbered `id` is closed, told who did it. Returns the name of the
    /// device it was, when there was one and it was not `by` itself.
    pub fn disconnect(&self, by: &Viewer, id: u32) -> Option<String> {
        // Never a guest's to ask, and a guest is removed with its invite
        // (`crate::guests`), not here.
        if by.guest.is_some() {
            return None;
        }
        let other = self
            .lock_viewers()
            .iter()
            .find(|v| v.id == id && v.id != by.id && v.guest.is_none())
            .cloned()?;
        other.conn.close(
            pace_protocol::control::CLOSE_TAKEN_OVER.into(),
            by.name.as_bytes(),
        );
        Some(other.name.clone())
    }

    /// `viewer` asks for the pointer drawn into the picture, or stops.
    /// Returns what to tell it now: whether the picture carries it as
    /// things stand (the capture thread may change that a moment later,
    /// and it is told again then).
    pub fn draw_pointer(&self, viewer: &Viewer, on: bool) -> Control {
        if viewer.draws_pointer.swap(on, Ordering::Relaxed) != on {
            self.pointer_asked.fetch_add(1, Ordering::Relaxed);
        }
        Control::PointerDrawn {
            drawn: on && *self.pointer_drawn.borrow(),
        }
    }

    /// Whether any viewer asks for the pointer in the picture, when that
    /// may have changed since `seen`: for the capture thread, one load a
    /// frame.
    pub fn pointer_wanted(&self, seen: &mut u32) -> Option<bool> {
        let now = self.pointer_asked.load(Ordering::Relaxed);
        if now == *seen {
            return None;
        }
        *seen = now;
        Some(
            self.lock_viewers()
                .iter()
                .any(|v| v.draws_pointer.load(Ordering::Relaxed)),
        )
    }

    /// What the capture made of the viewers' wish (`pointer_wanted`).
    pub fn pointer_drawn(&self, drawn: bool) {
        self.pointer_drawn.send_if_modified(|was| {
            let changed = *was != drawn;
            *was = drawn;
            changed
        });
    }

    /// The pointer's shape as `viewer` is to draw it, at the scale of the
    /// rung it rides, when that is not what it was last sent. `told` is
    /// its session's note of what it was sent.
    pub fn cursor_for(&self, viewer: &Viewer, told: &mut (u64, u32)) -> Option<Control> {
        // A guest is sent nothing of a screen that is not the desktop,
        // or one it may not see.
        if viewer.shut_out(self.blind.load(Ordering::Relaxed)) {
            return None;
        }
        let rung = viewer.rung();
        let now = self.shape.key(rung);
        if now == *told {
            return None;
        }
        *told = now;
        self.shape.at(rung)
    }

    /// What a session passes on to its viewer as it changes: the pointer's
    /// shape, the screen the computer shows, its monitors, and the count
    /// that moves with the list of viewers.
    pub fn follow(&self) -> Follow {
        let mut follow = Follow {
            cursor: self.cursor.subscribe(),
            showing: self.showing.subscribe(),
            monitors: self.monitors.subscribe(),
            here: self.here.subscribe(),
            upcoming: self.upcoming.subscribe(),
            pointer_drawn: self.pointer_drawn.subscribe(),
        };
        // A viewer that just joined is told how each stands now, not only
        // what changes from here on. (Its `Welcome` carries the monitors.)
        follow.cursor.mark_changed();
        follow.showing.mark_changed();
        follow.here.mark_changed();
        follow
    }

    /// Has the riders of `rung` told that their stream is about to change
    /// to this, so each opens a decoder for it ahead (`frames::beside`).
    /// Returns the change's number.
    fn tell_upcoming(&self, rung: u8, format: Format, size: (u32, u32), start: Vec<u8>) -> u32 {
        let id = self.upcoming_id.fetch_add(1, Ordering::Relaxed) + 1;
        let said = Arc::new(Upcoming {
            id,
            codec: format.codec,
            chroma: format.chroma,
            width: size.0,
            height: size.1,
            start,
        });
        self.upcoming
            .send_modify(|all| all[rung.min(LOW) as usize] = Some(said));
        id
    }

    /// What the riders of `rung` were last told is not what its stream
    /// became: one that moves there is told nothing ahead.
    fn forget_upcoming(&self, rung: u8) {
        self.upcoming.send_if_modified(|all| {
            all[rung.min(LOW) as usize] = None;
            false
        });
    }

    /// Whether every rider of `rung`, or device on its way there, that can
    /// be sent the change numbered `id` has a decoder ready for it.
    fn all_warm(&self, rung: u8, id: u32) -> bool {
        let blind = self.blind.load(Ordering::Relaxed);
        self.lock_viewers().iter().all(|v| {
            v.aim() != rung
                || v.down.load(Ordering::Relaxed)
                || v.shut_out(blind)
                || v.warm.load(Ordering::Relaxed) >= id
        })
    }

    /// What `viewer` is told of a change of the stream it rides, or is on
    /// its way to, unless it was: `told` is the rung and number it was
    /// last sent.
    pub fn upcoming_for(
        &self,
        viewer: &Viewer,
        all: &Ahead,
        told: &mut (u8, u32),
    ) -> Option<Control> {
        let rung = viewer.aim().min(LOW);
        let said = all[rung as usize].as_ref()?;
        let decodes = viewer.offer.decodes(Format::new(said.codec, said.chroma));
        if *told == (rung, said.id) || !decodes {
            if !decodes {
                // Nothing to wait for: it starts at no keyframe of it.
                viewer.warm.fetch_max(said.id, Ordering::Relaxed);
            }
            return None;
        }
        *told = (rung, said.id);
        Some(Control::Upcoming((**said).clone()))
    }

    /// The pointer watcher read a new shape, or what the computer's own
    /// screen shows.
    fn pointer_said(&self, said: Control) -> bool {
        match said {
            cursor @ Control::Cursor { .. } => {
                self.shape.take(cursor);
                self.cursor.send_modify(|n| *n += 1);
            }
            Control::Showing {
                screen,
                shells,
                unreadable,
                untypeable,
            } => {
                // A guest sees the desktop and nothing before it: not the
                // sign-in screen, the lock screen or a permission prompt.
                let blind = screen != pace_protocol::control::HostScreen::Desktop;
                let was = self.blind.swap(blind, Ordering::Relaxed);
                if blind {
                    // What every guest holds comes up at once: nothing it
                    // pressed on the desktop goes on acting on this screen.
                    let _ = self.input.send(InputJob::Screen);
                } else if was {
                    // The desktop is back: guests start again at a
                    // keyframe of it, on whichever rung each rides, and
                    // are sent the pointer's shape again.
                    self.ask_key(MAIN);
                    if self.low.wanted.load(Ordering::Relaxed) {
                        self.ask_key(LOW);
                    }
                    self.cursor.send_modify(|n| *n += 1);
                }
                self.showing.send_replace(Some(Control::Showing {
                    screen,
                    shells,
                    unreadable,
                    untypeable,
                }));
            }
            other => tracing::debug!(?other, "the pointer watcher said something unexpected"),
        }
        !self.stop.load(Ordering::Relaxed)
    }

    /// The datagrams of a frame `viewer` asks to have sent again, as far
    /// as the store still has them and the frame was sent to it, into
    /// `out`.
    pub fn resend(&self, viewer: &Viewer, req: &ResendRequest, out: &mut Vec<Bytes>) {
        out.clear();
        // Of no use to a viewer a recovery frame on its way skips over.
        if !viewer.was_sent(req.stream, req.frame) || viewer.recovering.skips(req.frame) {
            return;
        }
        self.store[viewer.rung().min(LOW) as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .lookup(req, out);
    }
}

/// What each rung's stream (main, low) is about to change to, or last did.
pub type Ahead = [Option<Arc<Upcoming>>; 2];

/// What a session passes on to its viewer as it changes
/// ([`Picture::follow`]).
pub struct Follow {
    pub upcoming: watch::Receiver<Ahead>,
    /// Moves when the pointer's shape, as some viewer is to draw it, may
    /// have changed (`Picture::cursor_for`).
    pub cursor: watch::Receiver<u64>,
    pub showing: watch::Receiver<Option<Control>>,
    pub monitors: watch::Receiver<Monitors>,
    pub here: watch::Receiver<u64>,
    /// Whether the picture carries the pointer (`Control::PointerDrawn`).
    pub pointer_drawn: watch::Receiver<bool>,
}

/// A device's name for the log and for other viewers.
pub fn shown_name(name: &str) -> &str {
    if name.is_empty() { "a device" } else { name }
}

/// A viewer's name as one of the owner's devices is told it: a guest's
/// is its own word, so it always says so first.
pub fn listed_name(viewer: &Viewer) -> String {
    match viewer.guest {
        Some(_) => format!("Guest {}", viewer.name),
        None => shown_name(&viewer.name).to_owned(),
    }
}

/// Names as the end of a sentence: "laptop", "laptop and tablet",
/// "laptop, tablet and 2 more".
pub fn names<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let all: Vec<&str> = names.map(shown_name).collect();
    match all.as_slice() {
        [] => "no device".to_owned(),
        [one] => (*one).to_owned(),
        [one, two] => format!("{one} and {two}"),
        [one, two, rest @ ..] => format!("{one}, {two} and {} more", rest.len()),
    }
}

#[cfg(test)]
mod tests;
