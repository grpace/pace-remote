//! One computer's screen inside the app's window: a tab of the open strip,
//! or a tile when every screen is shown side by side.
//!
//! The session is `pace_client`'s, as in the viewer's window and on the
//! phone, and the decoder, sound and controllers are `pace_viewer`'s. What
//! differs from the viewer's window is the drawing: each picture's planes
//! are copied off the decoder on the session's frame thread, go up to the
//! GPU as they are, and are made RGB by a shader as egui draws the window
//! (`picture`), so any number of screens share it on every renderer egui
//! has. A hardware decoder's picture makes a trip through system memory on
//! the way, which the viewer's window, drawing the decoder's own surface,
//! does not; Pop Out moves a screen to that window.
//!
//! The picture is placed once a frame ([`place`]) and the same rectangle
//! is given to the event loop for the pointer (`crate::input`), so a
//! click lands on the pixel it was made on. One stream pixel lands on one
//! screen pixel when the picture fits; a larger one is made smaller to
//! fit, and never larger.

use crate::{
    clip::Clipboard,
    input,
    ops::{self, Env},
    theme::{self, Type, radius, size, space},
    widgets::{self, Button, Icon, IconButton, MenuRow},
};
use eframe::egui::Pos2;
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Id, Rect, Sense, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Ui, Vec2, pos2, vec2,
};
use pace_client::{
    ConnectOptions, CursorImage, EndKind, EndedPanel, FilesHeld, Moment, Native,
    ReconnectingBanner, Session, SessionAct, SessionState, SessionStats, monitors, says,
};
use pace_network::lock::Locked;
use pace_protocol::{
    monitor::{Monitors, Shown},
    share::Clip,
    video::FrameMeta,
};
use pace_viewer::gamepad::PadWord;
use pace_viewer::{
    audio::{Audio, Sound},
    decode::Backend,
    events::{Bridge, Event as Said},
    pipeline::{self, Control, Decoding, Fresh},
};
use picture::Planes;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod draw;
mod pad;
mod picture;
#[cfg(not(target_os = "linux"))]
pub use picture::install as install_picture;
pub use picture::sweep as sweep_pictures;

pub use draw::*;

/// The newest decoded picture, on its way from the frame thread to the
/// interface. Only the newest is kept, unless the window waits for the
/// refresh (`PACE_VSYNC=1`) and the preset favors motion: then pictures
/// not yet due wait their turn, a frame or two at most
/// (`pace_client::Pacer`).
struct Frames {
    latest: Mutex<std::collections::VecDeque<Picture>>,
    /// When each picture is due.
    pacer: Mutex<pace_client::Pacer>,
    /// Buffers to reuse, so steady state allocates nothing per frame.
    spare: Mutex<Vec<Arc<Planes>>>,
    /// The screen is being drawn. While it is not (another tab is in
    /// front), pictures are decoded, which the decoder needs, and neither
    /// copied nor uploaded, which nobody would see.
    wanted: AtomicBool,
    /// A picture came while none was wanted.
    unseen: AtomicBool,
    /// The tab's size in physical pixels while the session opens, from its
    /// first frame, for the session to say from the start
    /// (`Session::set_view`).
    view_ahead: Mutex<Option<[u32; 2]>>,
    /// Counts the pictures taken, so each goes up to the GPU once.
    serial: AtomicU64,
    ctx: egui::Context,
}

struct Picture {
    planes: Arc<Planes>,
    meta: FrameMeta,
    /// When to show it, on `pace_client::pacing_clock_ns`.
    due_ns: i64,
}

/// The most pictures waiting: one showing soon, one behind it, and the
/// newest. Past that the oldest is dropped.
const MOST_WAITING: usize = 3;

impl Frames {
    /// Takes a decoded picture, on the frame thread: its planes copied
    /// into a buffer the GPU's last upload is done with.
    fn take(&self, fresh: Fresh<'_, '_>) {
        // Left on the GPU, as a screen nobody sees asks (`Screen::poll`):
        // the next picture shown is a whole one, asked for then.
        if !self.wanted.load(Ordering::Relaxed) || fresh.picture.gpu.is_some() {
            self.unseen.store(true, Ordering::Relaxed);
            // Now and then, so a screen still in front is drawn, says it
            // is wanted, and cannot stay frozen on its last picture.
            self.ctx.request_repaint_after(Duration::from_millis(500));
            return;
        }
        let mut planes = {
            let mut spare = self.spare.locked();
            match spare.iter().position(|p| Arc::strong_count(p) == 1) {
                Some(i) => spare.swap_remove(i),
                None => Arc::new(Planes::new()),
            }
        };
        let Some(into) = Arc::get_mut(&mut planes) else {
            return;
        };
        into.fill(
            fresh.picture,
            self.serial.fetch_add(1, Ordering::Relaxed) + 1,
        );
        let due_ns = self
            .pacer
            .locked()
            .arrived(pace_client::pacing_clock_ns(), fresh.meta.capture_us);
        let mut waiting = self.latest.locked();
        waiting.push_back(Picture {
            planes,
            meta: fresh.meta,
            due_ns,
        });
        let over = waiting.len().saturating_sub(MOST_WAITING);
        let dropped: Vec<Picture> = waiting.drain(..over).collect();
        drop(waiting);
        for previous in dropped {
            self.give_back(previous.planes);
        }
        if !crate::pacing::picture_arrived() {
            self.ctx.request_repaint();
        }
    }

    /// The newest picture due by `by_ns`: older ones due too are never
    /// shown, and go back. Also when the next one waiting is due.
    fn take_due(&self, by_ns: i64) -> (Option<Picture>, Option<i64>) {
        let mut waiting = self.latest.locked();
        let due = waiting.iter().take_while(|p| p.due_ns <= by_ns).count();
        let mut taken: Vec<Picture> = waiting.drain(..due).collect();
        let next = waiting.front().map(|p| p.due_ns);
        drop(waiting);
        let newest = taken.pop();
        for older in taken {
            self.give_back(older.planes);
        }
        (newest, next)
    }

    fn give_back(&self, planes: Arc<Planes>) {
        let mut spare = self.spare.locked();
        if spare.len() < 4 {
            spare.push(planes);
        }
    }
}

/// How long a screen goes undrawn before its computer is told nobody sees
/// it (`Session::set_stream_hidden`).
const HIDDEN_AFTER: Duration = Duration::from_secs(2);

/// The pictures the window took to draw, with their sessions: shown once
/// it has presented them ([`presented`]).
static DRAWING: Mutex<Vec<(Arc<Session>, u64)>> = Mutex::new(Vec::new());

/// The window has presented what it drew: each picture it took is shown,
/// for the delay the Session Bar, Statistics and Copy for AI say, as the
/// viewer's window counts a picture once it has presented it. Called by
/// the event loop after each event it hands the window.
pub fn presented() {
    let drawn = std::mem::take(&mut *DRAWING.locked());
    for (session, capture_us) in drawn {
        session.frame_shown(capture_us);
    }
}

/// What to open.
pub struct Open {
    pub member: String,
    pub address: String,
    /// The person chose Disconnect Others: end every other device's
    /// session there as this one joins.
    pub take_over: bool,
    /// The person chose Wake: wake the computer, then open it once it
    /// answers.
    pub wake: bool,
    /// Use this device as a second screen of the computer: a screen added
    /// beside its own, for someone sitting at it.
    pub second_screen: bool,
    /// Whether the session shares this device's clipboard.
    pub clipboard: bool,
    /// This computer's display in physical pixels, the most it shows at
    /// one stream pixel per screen pixel.
    pub display: Option<[u32; 2]>,
    /// The video codec the person asked for.
    pub codec: pace_viewer::decode::CodecWanted,
    /// And its display scale, in percent: what a screen the other
    /// computer makes for this one is given.
    pub scale: u32,
    /// The fastest this device's screen shows, for a picture preset that
    /// asks for all of it; 0 when it isn't known.
    pub screen_fps: u32,
    /// The computer is someone else's, and this device its guest: the
    /// invite's link and the name this device gave (Join as a Guest).
    /// `address` is then empty.
    pub guest: Option<(String, String)>,
}

/// The state of the link, as the screen shows it.
pub enum Link {
    /// Not yet answered.
    Connecting,
    Up,
    Reconnecting {
        reason: String,
        retry_at: Instant,
        /// What its banner says and offers (`pace_client`'s).
        banner: ReconnectingBanner,
    },
    /// Over: how, and the panel that says so (`pace_client`'s).
    Ended {
        kind: EndKind,
        panel: EndedPanel,
    },
}

/// What a notice's button does.
enum NoticeAct {
    /// About how the session opened.
    Restored(monitors::RestoredAction),
    /// Puts right a guest that sees nothing.
    Guest(pace_client::GuestFix),
    /// The Games picture, offered as play begins.
    UseGames,
}

/// What the person asked of a screen, for the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Disconnect,
    /// Put away a session that is over: its tab closes.
    Close,
    /// Open it again in the same tab: joining whoever has it open, with
    /// `take_over` disconnecting them (the person's choice), or with
    /// `wake` waking the computer first.
    Again {
        take_over: bool,
        wake: bool,
    },
    /// Move it to a window of its own, in full screen or not.
    PopOut {
        full: bool,
    },
    /// From the grid: show this one alone.
    ShowAlone,
    /// Look after this computer's guests: Invite a Guest, for it.
    Guests,
    /// Ask the computer to make this device's screen again, while the
    /// picture is black for want of it. The tab does it itself.
    TryAgain,
}

/// What a button of the core's panel or banner asks of the tab.
pub fn act_of(act: SessionAct) -> Option<Act> {
    Some(match act {
        SessionAct::Close => Act::Close,
        SessionAct::OpenAgain => Act::Again {
            take_over: false,
            wake: false,
        },
        SessionAct::DisconnectOthers => Act::Again {
            take_over: true,
            wake: false,
        },
        SessionAct::Wake => Act::Again {
            take_over: false,
            wake: true,
        },
        // The tab does it itself, on its session.
        SessionAct::ReconnectNow => return None,
    })
}

pub struct Screen {
    pub id: u64,
    /// The computer, by its name in the fleet: what opens it.
    pub member: String,
    /// The computer as people named it ("Family PC"), for every word.
    pub shown: String,
    /// This device is a second screen of the computer.
    pub second_screen: bool,
    /// The computer is someone else's and this device its guest: the
    /// invite's link and the name it gave, to open it again with.
    pub guest: Option<(String, String)>,
    /// A guest's visit ended (how, and the session's words): its tab
    /// closes onto Your Visit Ended, which says why and what is possible.
    pub guest_over: Option<(EndKind, String)>,
    opening: Option<mpsc::Receiver<Result<Arc<Session>, String>>>,
    pub session: Option<Arc<Session>>,
    events: mpsc::Receiver<Said>,
    control: Arc<Control>,
    frames: Arc<Frames>,
    /// The newest picture taken, as the GPU draws it (`picture`), and
    /// where the GPU can't: as egui's texture, and the picture it holds.
    planes: Option<Arc<Planes>>,
    gpu: picture::Gpu,
    texture: Option<(TextureHandle, u64)>,
    /// The picture's size as decoded, and the full size it stands for
    /// while the host sends it smaller: for a slow network, or for a
    /// preset that holds it to 1080p (`monitors::stands_for`).
    picture: [usize; 2],
    full: [usize; 2],
    pub link: Link,
    /// While connecting, what it says: "Connecting to studio…", and the
    /// address or what it waits for (`SessionState::Connecting`).
    connecting: (String, String),
    /// Whether a connection ever answered.
    worked: bool,
    /// Nothing heard from the host for a while (`pace_client::quiet_banner`):
    /// what the banner over the frozen picture says. Input is dropped
    /// meanwhile, in the core.
    quiet: Option<ReconnectingBanner>,
    /// The link is up and shows no picture: what the panel says
    /// (`Session::no_picture`).
    blank: Option<pace_client::NoPicturePanel>,
    pictured: bool,
    connected_at: Instant,
    encoder: String,
    audio: Audio,
    /// The person muted it; apart from that, only the screen in front of
    /// a window that shows is heard.
    muted: bool,
    monitors: Option<Monitors>,
    monitors_read: Instant,
    cursor: Option<CursorImage>,
    /// Counts the pointer shapes the host sent, so a new one is worn.
    cursor_serial: u64,
    /// The host's pointer as a picture, for when another device moves it:
    /// made from the shape numbered beside it.
    pointer_drawn: Option<(u64, TextureHandle)>,
    /// Where it was last drawn, and when it last moved.
    pointer_at: Option<((f64, f64), Instant)>,
    /// The other devices that have this computer open, as last read.
    here: Vec<pace_client::OtherDevice>,
    here_read: Instant,
    notice: Option<(Vec<String>, Instant)>,
    /// What the notice's button does, and its words.
    notice_action: Option<(NoticeAct, String)>,
    /// Where the notice was drawn, while it takes a press: the pointer is
    /// the app's there.
    notice_rect: Option<Rect>,
    /// The question before making a screen the main one.
    asking_main: Option<monitors::MainConfirm>,
    stats: Option<SessionStats>,
    stats_read: Instant,
    troubled_until: Option<Instant>,
    given_up: u64,
    /// What the host takes, once it said: (clipboard, files).
    allowed: Option<(bool, bool)>,
    /// Whether this device shares its clipboard in this session.
    pub shares: bool,
    /// The clipboard content this computer already has: what it gave, or
    /// was offered last.
    known: Option<u64>,
    /// An ask of the clipboard's thread whose answer becomes `known`:
    /// what it held when the session started, or once this computer's
    /// copy was put there. Nothing is offered until it is answered.
    known_after: Option<crate::clip::Ask>,
    /// What its session last said is being dragged there, for the app to
    /// act on with the mouse it holds.
    pub dragged: Option<(u64, Vec<pace_client::DraggedItem>, Option<String>)>,
    /// Whether it had the keyboard at the last look.
    had_keyboard: bool,
    /// The Super (Windows) keys go to it too.
    pub capture: bool,
    /// The mouse is locked to the picture, for games and 3D programs.
    pub mouse_locked: bool,
    /// What Statistics shows, as of the last second.
    statistics: pace_client::Statistics,
    /// Fit to Window or Actual Size, as chosen for this computer (`None`:
    /// `monitors::fills` decides), read once the computer answered.
    size_choice: Option<monitors::PictureSize>,
    size_read: bool,
    /// Whether it was last drawn larger than its pixels, to fill its space.
    filled: bool,
    /// Where the bar's handle and the picture state's chip were drawn:
    /// the pointer is the app's there, and a click on them never reaches
    /// the computer.
    handle_rect: Option<Rect>,
    chip_rect: Option<Rect>,
    /// When the bar last went away: where it stood calls it back only for
    /// a moment after (`BAND_KEPT`).
    bar_closed_at: Option<Instant>,
    /// The bar was opened from the keyboard (Ctrl+Alt+Shift+M): its first
    /// button takes the keyboard, and it stays until Escape or a choice.
    pub bar_keys: bool,
    bar_focus_due: bool,
    /// The pointer pressed the bar, or a menu of it is open: the picture
    /// gets the keyboard back after (`give_keys_back`).
    bar_used: bool,
    /// Reconnect Now was pressed on the Waiting banner, at this time: its
    /// button is busy for the attempt.
    quiet_retry: Option<Instant>,
    /// This tab is the app's Full Screen, and whether Capture Keys was on
    /// before it (full screen takes every key, as the viewer's does).
    pub full_screen: bool,
    capture_before_full: Option<bool>,
    /// This device's zoom of the picture (a pinch): how many times larger
    /// it is drawn, and the point of it, as fractions, in the middle of
    /// the part that shows. 1 shows it whole.
    zoom_scale: f32,
    /// The display the window moved to, for the session to hear
    /// (`follow_display`).
    display_due: Option<crate::workspace::DisplayFacts>,
    /// The window's display refreshes every this many nanoseconds; 0
    /// until it says.
    refresh_ns: i64,
    zoom_center: Vec2,
    /// A pinch under way: the zoom it began at, and the point of the
    /// picture under the fingers then, as fractions.
    zoom_pinch: Option<(f32, Vec2)>,
    /// Where the picture showed when last drawn, whole, and its size in
    /// the stream's pixels: a new size shows it whole again.
    zoom_view: Option<Rect>,
    zoom_full: [usize; 2],
    /// The picture's state while it is less than it could be
    /// (`Session::picture_state`), and until when its label shows beside
    /// its mark as it begins.
    picture_state: Option<pace_client::PictureState>,
    state_cue_until: Option<Instant>,
    /// What the host last said of the codec this device asked for.
    codec_note_was: Option<String>,
    /// When it last became live, for the Fleet page.
    pub live_since: Option<Instant>,
    /// When it was last drawn.
    drawn_at: Instant,
    /// Pictures went unconverted since it was last drawn.
    skipped: bool,
    /// The bar that floats over the picture: whether it is open, where it
    /// was drawn, since when the pointer has rested at the picture's top,
    /// and until when it stays after the first picture, to be seen once.
    bar_open: bool,
    bar_rect: Option<Rect>,
    /// Where the bar last stood, while it is away: resting the pointer
    /// there brings it back.
    bar_band: Option<Rect>,
    at_top_since: Option<Instant>,
    bar_until: Option<Instant>,
    bar_shown_once: bool,
    /// The touch controller over the picture, on a touchscreen, while the
    /// person has it shown; and its edit bar, while it is drawn.
    pub pad: Option<Arc<Mutex<pace_viewer::touch_pad_view::DeskPad>>>,
    pad_bar: Option<Rect>,
    /// Where a finger last was over the window, and when.
    touched_at: Option<(Pos2, Instant)>,
}

/// Where a picture of `stream` pixels goes in `area`: at one stream pixel
/// per screen pixel when it fits and is not to `fill` the area, else as
/// large as fits, keeping its shape; centered, on whole screen pixels.
/// `ppp` is screen pixels per point. Returns the rectangle in points and
/// whether it is exact.
pub fn place(stream: [usize; 2], area: Rect, ppp: f32, fill: bool) -> (Rect, bool) {
    // Rounded, not cut: an area a hair under the picture's size in points
    // (903 pixels that come to 902.999) still takes the picture one to one.
    let (aw, ah) = (
        (area.width() * ppp).round().max(1.0),
        (area.height() * ppp).round().max(1.0),
    );
    let (sw, sh) = (stream[0].max(1) as f32, stream[1].max(1) as f32);
    let exact = sw <= aw && sh <= ah && !fill;
    // The limiting side fills the area exactly; only the other one is
    // computed, so rounding never leaves a sliver along a full edge.
    let (w, h) = if exact {
        (sw, sh)
    } else if aw * sh <= ah * sw {
        (aw, (sh * aw / sw).round().max(1.0))
    } else {
        ((sw * ah / sh).round().max(1.0), ah)
    };
    let left = (area.left() * ppp).round() + ((aw - w) / 2.0).floor();
    let top = (area.top() * ppp).round() + ((ah - h) / 2.0).floor();
    (
        Rect::from_min_size(pos2(left / ppp, top / ppp), vec2(w / ppp, h / ppp)),
        exact,
    )
}

impl Screen {
    /// Starts a session with `what.member` and returns at once: the
    /// decoder is tried and the connection made on a thread of their own,
    /// since a GPU decoder can take a few hundred milliseconds to open.
    pub fn open(env: &Env, rt: &tokio::runtime::Handle, id: u64, what: Open) -> Self {
        let ctx = env.ctx.clone();
        let (bridge, events) = Bridge::new({
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        });
        let control = Arc::new(Control::default());
        let frames = Arc::new(Frames {
            latest: Mutex::new(std::collections::VecDeque::new()),
            pacer: Mutex::new(pace_client::Pacer::new(false)),
            spare: Mutex::new(Vec::new()),
            wanted: AtomicBool::new(true),
            unseen: AtomicBool::new(false),
            view_ahead: Mutex::new(None),
            serial: AtomicU64::new(0),
            ctx: ctx.clone(),
        });
        // The sound device opens before connecting, so the host is asked
        // for sound only when it can be played.
        let audio = Audio::open(pace_network::audio_off_by_environment());
        let sound = audio.wanted();
        let (tx, opening) = mpsc::channel();
        let shares = what.clipboard;
        let member = what.member.clone();
        let second_screen = what.second_screen;
        let guest = what.guest.clone();
        // What it says until the session does.
        let member_words = member.trim_end_matches(" (Guest)").to_owned();

        {
            let (env, rt, control, frames) =
                (env.clone(), rt.clone(), control.clone(), frames.clone());
            let _ = std::thread::Builder::new()
                .name("open-screen".into())
                .spawn(move || {
                    let started = start(&env, &rt, what, sound, bridge, control, frames);
                    let _ = tx.send(started.map_err(|e| format!("{e:#}")));
                    env.ctx.request_repaint();
                });
        }
        Self {
            id,
            // A guest's tab keeps its own key; its words say the computer.
            shown: member.trim_end_matches(" (Guest)").to_owned(),
            member,
            second_screen,
            guest,
            guest_over: None,
            opening: Some(opening),
            session: None,
            events,
            control,
            frames,
            planes: None,
            gpu: picture::Gpu::default(),
            texture: None,
            picture: [0, 0],
            full: [0, 0],
            link: Link::Connecting,
            // How it is reached is said once the session knows it: never
            // an address and port, which a person can do nothing with.
            connecting: match pace_client::connecting_state(&member_words, "") {
                SessionState::Connecting { title, message } => (title, message),
                _ => Default::default(),
            },
            worked: false,
            quiet: None,
            blank: None,
            pictured: false,
            connected_at: Instant::now(),
            encoder: String::new(),
            audio,
            muted: false,
            monitors: None,
            monitors_read: Instant::now(),
            cursor: None,
            cursor_serial: 0,
            pointer_drawn: None,
            pointer_at: None,
            here: Vec::new(),
            here_read: Instant::now(),
            notice: None,
            notice_action: None,
            notice_rect: None,
            asking_main: None,
            stats: None,
            stats_read: Instant::now(),
            picture_state: None,
            state_cue_until: None,
            codec_note_was: None,
            zoom_scale: 1.0,
            display_due: None,
            refresh_ns: 0,
            zoom_center: vec2(0.5, 0.5),
            zoom_pinch: None,
            zoom_view: None,
            zoom_full: [0, 0],
            troubled_until: None,
            given_up: 0,
            allowed: None,
            shares,
            known: None,
            known_after: None,
            dragged: None,
            had_keyboard: false,
            capture: false,
            mouse_locked: false,
            statistics: Default::default(),
            size_choice: None,
            size_read: false,
            filled: false,
            handle_rect: None,
            chip_rect: None,
            bar_closed_at: None,
            bar_keys: false,
            bar_focus_due: false,
            bar_used: false,
            quiet_retry: None,
            full_screen: false,
            capture_before_full: None,
            live_since: None,
            drawn_at: Instant::now(),
            skipped: false,
            bar_open: false,
            bar_rect: None,
            bar_band: None,
            pad: None,
            pad_bar: None,
            touched_at: None,
            at_top_since: None,
            bar_until: None,
            bar_shown_once: false,
        }
    }

    /// The window is on another display now, or its display changed: the
    /// computer hears of it at the next poll, once the session is open.
    pub fn follow_display(&mut self, facts: crate::workspace::DisplayFacts) {
        self.display_due = Some(facts);
    }

    /// Input reaches the host: the link is up and a picture shows what it
    /// does.
    pub fn live(&self) -> bool {
        matches!(self.link, Link::Up)
            && self.quiet.is_none()
            && self.blank.is_none()
            && self.pictured
    }

    /// Opening, before its first picture: what it says is Connecting, and
    /// Cancel.
    pub fn connecting(&self) -> bool {
        match self.link {
            Link::Connecting => true,
            Link::Up => self.quiet.is_none() && self.blank.is_none() && !self.pictured,
            _ => false,
        }
    }

    /// Over: only Open Again or closing the tab is left.
    pub fn over(&self) -> bool {
        matches!(self.link, Link::Ended { .. })
    }

    /// What it is doing, in the Fleet page's words.
    pub fn state(&self) -> ops::SessionState {
        match &self.link {
            Link::Connecting => ops::SessionState::Connecting,
            Link::Up if self.quiet.is_some() => ops::SessionState::Waiting,
            Link::Up if self.blank.is_some() => ops::SessionState::NoPicture,
            Link::Up if !self.pictured => ops::SessionState::Connecting,
            Link::Up => ops::SessionState::Live,
            Link::Reconnecting { reason, .. } => ops::SessionState::Reconnecting(reason.clone()),
            Link::Ended {
                kind: EndKind::TakenOver { by },
                ..
            } => ops::SessionState::TakenOver(if by.is_empty() {
                "another device".to_owned()
            } else {
                by.clone()
            }),
            Link::Ended { panel, .. } => ops::SessionState::Ended(panel.body.clone()),
        }
    }

    /// How it is doing, as its tab and its tile say it: a lamp (the
    /// spinner while it works) and the word for it.
    pub fn status(&self) -> (widgets::Lamp, &'static str) {
        use widgets::Lamp;
        match &self.link {
            Link::Up if self.live() => (Lamp::Live, "Open"),
            Link::Up if self.quiet.is_some() => (Lamp::Attention, "No Answer"),
            Link::Up if self.blank.is_some() => (Lamp::Attention, "No Picture"),
            Link::Up | Link::Connecting => (Lamp::Working, "Connecting"),
            Link::Reconnecting { .. } => (Lamp::Working, "Reconnecting"),
            Link::Ended {
                kind: EndKind::TakenOver { .. },
                ..
            } => (Lamp::Idle, "Disconnected"),
            Link::Ended {
                kind: EndKind::Full { .. },
                ..
            } => (Lamp::Idle, "Full"),
            // Left on purpose, by either side (opened again in another
            // window, ended there): nothing failed.
            Link::Ended {
                kind: EndKind::Closed,
                ..
            } => (Lamp::Idle, "Ended"),
            Link::Ended { .. } => (Lamp::Failed, "Ended"),
        }
    }

    /// The delay in words, while live: the core's, the same in every app.
    pub fn delay_words(&self) -> Option<String> {
        let stats = self.stats.as_ref().filter(|_| self.live())?;
        Some(pace_client::delay_words(stats.clone()))
    }

    /// The delay, only while the link is slow enough to matter (the Meter
    /// at two bars or fewer): what a tab says beside its name.
    pub fn slow_delay(&self) -> Option<String> {
        self.meter()
            .filter(|(bars, _)| *bars <= 2)
            .and_then(|_| self.delay_words())
    }

    /// The link dropped, so Reconnect has something to do.
    pub fn dropped(&self) -> bool {
        !matches!(self.link, Link::Up | Link::Connecting)
    }

    /// Reconnect: tries now while it is coming back by itself, or asks
    /// for it to be opened again once it ended.
    pub fn reconnect(&mut self) -> Option<Act> {
        match &self.link {
            Link::Reconnecting { .. } => {
                if let Some(session) = &self.session {
                    session.resume();
                }
                None
            }
            // The panel's own step: Disconnect Others, Wake or Open
            // Again.
            Link::Ended { panel, .. } => {
                let main = panel.buttons.iter().find(|b| b.primary)?;
                act_of(main.act)
            }
            _ => None,
        }
    }

    /// Where the picture goes in `room`: the whole of it until there is a
    /// picture.
    pub fn fitted(&self, room: Rect, ppp: f32) -> Rect {
        if self.full == [0, 0] {
            room
        } else {
            place(self.full, room, ppp, self.fills(room, ppp)).0
        }
    }

    /// Whether the picture is drawn larger than its pixels to fill `room`:
    /// Fit to Window or Actual Size, as chosen for this computer, else in
    /// Full Screen, or when it is much smaller than the tab
    /// (`monitors::fills`).
    pub fn fills(&self, room: Rect, ppp: f32) -> bool {
        let px = |v: f32| (v * ppp).round().max(1.0) as u32;
        monitors::fills(
            self.size_choice,
            self.full.map(|v| v as u32),
            [px(room.width()), px(room.height())],
            self.full_screen,
        )
    }

    /// A picture preset, chosen for this computer.
    fn choose_preset(&mut self, preset: pace_client::PicturePreset) {
        if let Some(session) = &self.session {
            session.set_picture_preset(preset);
        }
        let mouse = self.types() && !self.mouse_locked;
        self.say(says(Moment::PictureChosen { preset, mouse }));
    }

    /// Fit to Window or Actual Size, chosen in the Picture menu: remembered
    /// for this computer, in this app and its viewer alike.
    pub fn choose_size(&mut self, size: monitors::PictureSize) {
        self.size_choice = Some(size);
        if let Some(session) = &self.session {
            session.set_picture_size(size);
        }
    }

    /// The app's own parts drawn over the picture, where the pointer is
    /// the app's: the bar's handle, the picture state's chip, a notice,
    /// the touch controller's edit bar.
    pub fn own_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.handle_rect
            .into_iter()
            .chain(self.chip_rect)
            .chain(self.pad_bar())
            .chain(self.notice_rect())
    }

    /// Opens the Session Bar from the keyboard (Ctrl+Alt+Shift+M), with
    /// its first button holding the keyboard; again, it closes and the
    /// picture has the keys back.
    pub fn toggle_bar_keys(&mut self) {
        self.bar_keys = !self.bar_keys;
        self.bar_focus_due = self.bar_keys;
        if !self.bar_keys {
            self.bar_until = None;
            self.frames
                .ctx
                .memory_mut(|m| m.request_focus(self.widget()));
        }
    }

    /// The app's window went full screen with this screen alone in it, or
    /// came back: every key is the computer's meanwhile, as in the
    /// viewer's full screen, and Capture Keys is as it was after.
    pub fn set_full_screen(&mut self, on: bool) {
        if on == self.full_screen {
            return;
        }
        self.full_screen = on;
        self.bar_until = None;
        // How to come back, once while the app runs.
        static HINTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if on {
            self.capture_before_full = Some(self.capture);
            self.capture = self.types();
            if HINTED.swap(true, Ordering::Relaxed) {
                return;
            }
            self.say(vec![
                format!("Every key goes to {} now.", self.shown),
                "Ctrl+Alt+Shift+F leaves full screen. Rest the pointer on the top edge for the \
                 Session Bar."
                    .to_owned(),
            ]);
        } else if let Some(was) = self.capture_before_full.take() {
            self.capture = was;
        }
    }

    /// The Meter's lit bars (4 is excellent) and the delay, while live.
    pub fn meter(&self) -> Option<(u8, Duration)> {
        let stats = self.stats.as_ref().filter(|_| self.live())?;
        // The one delay every Session Bar shows (`SessionStats::delay_ms`).
        let delay = if stats.delay_ms > 0.0 {
            stats.delay_ms
        } else {
            stats.rtt_ms
        };
        Some((
            4 - self.level(stats).min(3),
            Duration::from_secs_f64(delay.max(0.0) / 1000.0),
        ))
    }

    /// What the Meter and the delay say, whole, for their tooltip:
    /// "Excellent · Delay 12 ms · Round Trip 2 ms".
    pub fn meter_words(&self) -> String {
        let Some(stats) = self.stats.as_ref().filter(|_| self.live()) else {
            return String::new();
        };
        let word = pace_client::quality_word(self.level(stats));
        match self.delay_words() {
            Some(delay) => format!(
                "{word} \u{b7} Delay {delay} \u{b7} Round Trip {:.0} ms",
                stats.rtt_ms
            ),
            None => word,
        }
    }

    /// The core's grade, the same in every app: the path, then the delay
    /// the bar shows beside the word.
    fn level(&self, stats: &SessionStats) -> u8 {
        pace_client::quality_level(
            stats.clone(),
            self.troubled_until.is_some_and(|t| Instant::now() < t),
        )
    }

    /// The picture's rectangle at this device's zoom, for `view`, where
    /// it shows whole.
    pub fn zoomed(&mut self, view: Rect) -> Rect {
        if self.zoom_full != self.full {
            self.zoom_full = self.full;
            self.zoom_scale = 1.0;
            self.zoom_center = vec2(0.5, 0.5);
            self.zoom_pinch = None;
        }
        self.zoom_view = Some(view);
        if self.zoom_scale <= 1.0 {
            return view;
        }
        let size = view.size() * self.zoom_scale;
        let min = view.center() - self.zoom_center * size;
        Rect::from_min_size(min, size)
    }

    /// A step of a pinch, at a point in the window's physical pixels
    /// (`ppp` to a point): what was under the fingers stays under them,
    /// from the whole picture to eight times its size, and the picture
    /// never leaves a gap at an edge.
    pub fn zoom(&mut self, step: crate::input::Zoom, ppp: f32) {
        use crate::input::Zoom;
        let Some(view) = self.zoom_view else {
            return;
        };
        let rect = |scale: f32, center: Vec2| {
            let size = view.size() * scale;
            Rect::from_min_size(view.center() - center * size, size)
        };
        let fraction = |r: Rect, at: Pos2| (at - r.min) / r.size().max(vec2(1.0, 1.0));
        // Where `fraction` of the picture lands at `at`, at `scale`.
        let place = |me: &mut Self, scale: f32, under: Vec2, at: Pos2| {
            let scale = scale.clamp(1.0, 8.0);
            let size = view.size() * scale;
            let min = at - under * size;
            let center = (view.center() - min) / size.max(vec2(1.0, 1.0));
            let half = 0.5 / scale;
            me.zoom_scale = scale;
            me.zoom_center = vec2(
                center.x.clamp(half, 1.0 - half),
                center.y.clamp(half, 1.0 - half),
            );
        };
        let point = |x: f64, y: f64| pos2(x as f32 / ppp, y as f32 / ppp);
        let now = rect(self.zoom_scale.max(1.0), self.zoom_center);
        match step {
            Zoom::Begin(x, y) => {
                self.zoom_pinch = Some((self.zoom_scale, fraction(now, point(x, y))));
            }
            Zoom::Pinch(scale, x, y) => {
                if let Some((from, under)) = self.zoom_pinch {
                    place(self, from * scale as f32, under, point(x, y));
                }
            }
            Zoom::End => {
                self.zoom_pinch = None;
                // Nearly whole is whole.
                if self.zoom_scale < 1.05 {
                    self.zoom_scale = 1.0;
                    self.zoom_center = vec2(0.5, 0.5);
                }
            }
            Zoom::Pan(dx, dy) => {
                let scale = self.zoom_scale.max(1.0);
                let size = (view.size() * scale).max(vec2(1.0, 1.0));
                let center = self.zoom_center - vec2(dx as f32, dy as f32) / ppp / size;
                let half = 0.5 / scale;
                self.zoom_center = vec2(
                    center.x.clamp(half, 1.0 - half),
                    center.y.clamp(half, 1.0 - half),
                );
            }
            Zoom::By(factor, x, y) => {
                let at = point(x, y);
                let under = fraction(now, at);
                place(self, self.zoom_scale * factor as f32, under, at);
                if self.zoom_scale < 1.02 {
                    self.zoom_scale = 1.0;
                    self.zoom_center = vec2(0.5, 0.5);
                }
            }
        }
        self.frames.ctx.request_repaint();
    }

    /// Shows a notice over the picture for as long as its words take to
    /// read (`pace_client::kit::picture_notice_ms`, the same on every
    /// platform).
    pub fn say(&mut self, lines: Vec<String>) {
        let ms = pace_client::kit::picture_notice_ms(lines.join(" "), String::new());
        self.notice = Some((lines, Instant::now() + Duration::from_millis(ms.into())));
        self.notice_action = None;
    }

    /// Where the notice over the picture was drawn, while it takes a press.
    pub fn notice_rect(&self) -> Option<Rect> {
        self.notice_rect
    }

    /// "Added Screen" while the picture is one, for beside the name.
    pub fn added_status(&self) -> Option<&'static str> {
        self.monitors
            .as_ref()
            .is_some_and(|m| m.shown == Shown::Fitted)
            .then_some(monitors::ADDED_STATUS)
    }

    /// The question before making a screen the main one, while someone is
    /// at the computer.
    fn ask_main(&mut self, ctx: &egui::Context) {
        let Some(question) = self.asking_main.clone() else {
            return;
        };
        let mut answer = None;
        let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
        let id = Id::unique(("ask-main", self.id));
        let modal = widgets::dialog(ctx, id, false, |ui| {
            widgets::dialog_title(ui, &question.title);
            widgets::sentence(ui, &question.detail);
            widgets::dialog_buttons_in_order(ui, |ui| {
                if widgets::Button::secondary(&question.cancel)
                    .show(ui)
                    .clicked()
                {
                    answer = Some(false);
                }
                if widgets::Button::primary(&question.confirm)
                    .show(ui)
                    .clicked()
                    || enter
                {
                    answer = Some(true);
                }
            });
        });
        if modal.should_close() {
            answer = answer.or(Some(false));
        }
        if let Some(yes) = answer {
            self.asking_main = None;
            if yes && let Some(session) = &self.session {
                session.confirm_main();
            }
        }
    }

    /// Does what a notice's button offers. Returns what the workspace does
    /// for it, where the tab can't.
    fn notice_acted(&mut self, action: NoticeAct) -> Option<Act> {
        let session = self.session.as_ref()?;
        let action = match action {
            NoticeAct::Restored(action) => action,
            // A guest that sees nothing: what puts it right.
            NoticeAct::Guest(pace_client::GuestFix::ShowMonitor { id }) => {
                let wanted = Shown::Monitor(id);
                let words = self.monitors.as_ref().map(|list| {
                    says(Moment::Showing {
                        what: monitors::describe(list, &wanted),
                    })
                });
                session.choose_monitor(wanted);
                if let Some(lines) = words {
                    self.say(lines);
                }
                return None;
            }
            NoticeAct::Guest(pace_client::GuestFix::OneScreenOff) => {
                session.set_one_screen(false, false);
                return None;
            }
            NoticeAct::Guest(pace_client::GuestFix::ChooseScreens) => return Some(Act::Guests),
            NoticeAct::UseGames => {
                self.choose_preset(pace_client::PicturePreset::Games);
                return None;
            }
        };
        match action {
            monitors::RestoredAction::ShowOwn => {
                let list = self.monitors.as_ref();
                if let Some((list, m)) = list.and_then(|l| Some((l, l.fallback()?))) {
                    let wanted = Shown::Monitor(m.id.clone());
                    let what = monitors::describe(list, &wanted);
                    session.choose_monitor(wanted);
                    self.say(says(Moment::Showing { what }));
                }
            }
            monitors::RestoredAction::MakeMain => {
                session.add_screen(monitors::JoinWay::Main);
            }
        }
        None
    }

    fn end(&mut self, kind: EndKind, panel: EndedPanel) {
        tracing::info!(
            "the session with {} ended: {} {}",
            self.member,
            panel.title,
            panel.body
        );
        self.link = Link::Ended { kind, panel };
        self.live_since = None;
        self.notice = None;
    }

    /// The newest picture, whole and with nothing of the app's over it.
    pub fn newest(&self) -> Option<Arc<Planes>> {
        self.planes.clone()
    }

    /// Ends the session: the host is told, and the tab can go.
    pub fn close(&mut self) {
        if let Some(session) = &self.session {
            session.close();
        }
    }

    /// Waits, a moment at most, until the session has let go of its
    /// decoder: the app is quitting, and a program that exits while a GPU
    /// decoder is still closing on another thread crashes in the driver.
    pub fn wait_closed(&self) {
        if self.session.is_some() {
            self.control.wait_ended(Duration::from_millis(800));
        }
    }

    /// The remote pointer's shape and a number that changes with it.
    pub fn pointer(&self) -> Option<(&CursorImage, u64)> {
        self.cursor.as_ref().map(|c| (c, self.cursor_serial))
    }

    /// Screen pixels per stream pixel, as last drawn.
    pub fn scale(&self, shown: Rect, ppp: f32) -> f32 {
        shown.width() * ppp / self.full[0].max(1) as f32
    }

    /// Shows the next of the computer's monitors.
    pub fn next_monitor(&mut self) {
        let list = self.monitors.as_ref().filter(|m| m.choosable());
        // The one after the one last asked for, which the host may not
        // show yet, so every press counts: asked for even when shown.
        let next = self.session.as_ref().and_then(|s| s.next_monitor_choice());
        match (list, next) {
            (Some(list), Some(wanted)) => {
                let what = monitors::describe(list, &wanted);
                if let Some(session) = &self.session {
                    session.choose_monitor(wanted);
                }
                self.say(says(Moment::Showing { what }));
            }
            (Some(_), _) => {}
            (None, _) => self.say(says(Moment::OneMonitor {
                host: self.shown.clone(),
            })),
        }
    }

    /// Whether the person muted it.
    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        let moment = match self.audio.sound() {
            Sound::Off(why) => Moment::NoSound { why },
            _ => Moment::Muted { muted: self.muted },
        };
        self.say(says(moment));
    }

    /// This device may type and point: always, unless it is a guest whose
    /// owner has not given it the keyboard and mouse.
    pub fn types(&self) -> bool {
        self.guest.is_none()
            || self
                .session
                .as_ref()
                .and_then(|s| s.guest_seat())
                .is_some_and(|seat| seat.keyboard_mouse)
    }

    /// What a guest that may only watch is told when it reaches for the
    /// keyboard or the mouse.
    fn watch_only(&mut self) {
        let name = self.shown.clone();
        self.say(vec![format!(
            "{name}'s owner lets you watch: typing and clicking are theirs to give."
        )]);
    }

    /// Capture Keys, on or off. With the mouse locked it lets go of both.
    pub fn toggle_capture(&mut self) {
        if !self.types() {
            return self.watch_only();
        }
        if self.mouse_locked {
            self.mouse_locked = false;
            self.capture = false;
            return self.say(says(Moment::Released));
        }
        self.capture = !self.capture;
        self.say(says(Moment::KeysCaptured {
            host: self.shown.clone(),
            on: self.capture,
        }));
    }

    /// Locks the mouse to this tab's picture, or lets it go.
    pub fn toggle_mouse_lock(&mut self) {
        if !self.types() {
            return self.watch_only();
        }
        self.mouse_locked = !self.mouse_locked;
        self.say(says(Moment::MouseLocked {
            on: self.mouse_locked,
        }));
    }

    /// Ctrl+Alt+Del, which this computer keeps for itself, as a sequence.
    pub fn ctrl_alt_del(&self) {
        let Some(session) = self.session.as_ref().filter(|_| self.live()) else {
            return;
        };
        for (usage, down) in [
            (0xE0, true),
            (0xE2, true),
            (0x4C, true),
            (0x4C, false),
            (0xE2, false),
            (0xE0, false),
        ] {
            session.key(usage, down);
        }
    }

    /// Files dropped on the picture go to the computer's Downloads.
    pub fn send_files(&mut self, paths: Vec<std::path::PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let host = self.shown.clone();
        let why = match (&self.session, self.allowed) {
            (Some(session), Some((_, true))) if self.live() => {
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                session.send_files(paths.clone());
                return self.say(says(Moment::FilesSending { host, paths }));
            }
            (_, Some((_, false))) => FilesHeld::Off,
            _ if self.live() => FilesHeld::NotSaid,
            _ => FilesHeld::NotConnected,
        };
        self.say(says(Moment::FilesHeld { host, why }));
    }

    /// What its session said is being dragged, once, with what the app
    /// needs to take the drag over.
    #[allow(clippy::type_complexity)]
    pub fn take_dragged(
        &mut self,
    ) -> Option<(
        Arc<Session>,
        String,
        u64,
        Vec<pace_client::DraggedItem>,
        Option<String>,
    )> {
        let (serial, items, why_not) = self.dragged.take()?;
        let session = self.session.clone()?;
        Some((session, self.member.clone(), serial, items, why_not))
    }

    /// The computer's name, as a notice says it.
    pub fn host_name(&self) -> &str {
        &self.shown
    }

    /// Looks at everything the session said since the last frame, and
    /// takes its newest picture. `keyboard` says this screen has the
    /// keyboard and the app's window the focus: only then is its
    /// clipboard shared and its sound heard. Returns what its host said
    /// about this computer's controllers.
    pub fn poll(
        &mut self,
        _ctx: &egui::Context,
        clipboard: &mut Clipboard,
        keyboard: bool,
        heard: bool,
        minimized: bool,
    ) -> Vec<PadWord> {
        let mut rumble = Vec::new();
        let name = self.shown.clone();
        if let Some(opening) = &self.opening {
            match opening.try_recv() {
                Ok(Ok(session)) => {
                    self.audio.attach(&session);
                    self.session = Some(session);
                    self.opening = None;
                }
                Ok(Err(why)) => {
                    self.opening = None;
                    self.end(
                        EndKind::Other,
                        pace_client::session_stopped(None, name.clone(), why, false),
                    );
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.opening = None;
                    self.end(
                        EndKind::Other,
                        pace_client::session_stopped(
                            None,
                            name.clone(),
                            "The session couldn't start.".into(),
                            false,
                        ),
                    );
                }
            }
        }
        // The decoder stopped for good: the session cannot go on.
        if let Some(why) = self.control.take_failure() {
            self.close();
            self.end(
                EndKind::Other,
                pace_client::session_stopped(self.session.as_deref(), name.clone(), why, true),
            );
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                Said::State(SessionState::Connecting { title, message }) => {
                    self.connecting = (title, message);
                }
                Said::State(SessionState::Connected { info }) => {
                    let again = matches!(self.link, Link::Reconnecting { .. });
                    let changed = !info.encoder.is_empty()
                        && !self.encoder.is_empty()
                        && info.encoder != self.encoder;
                    self.encoder = info.encoder.clone();
                    self.audio.connected(info.sound_off.clone());
                    self.monitors = self.session.as_ref().and_then(|s| s.monitor_list());
                    (self.pictured, self.connected_at) = (false, Instant::now());
                    (self.link, self.quiet, self.worked) = (Link::Up, None, true);
                    if again {
                        // A host that came back on another encoder says
                        // so: it may be slower, or look different.
                        self.say(says(Moment::Reconnected {
                            host: name.clone(),
                            codec: changed.then(|| self.encoder.clone()),
                        }));
                    }
                }
                Said::State(SessionState::Reconnecting {
                    reason,
                    attempt: _,
                    wait_ms,
                    banner,
                }) => {
                    (self.allowed, self.live_since, self.quiet) = (None, None, None);
                    self.link = Link::Reconnecting {
                        banner,
                        reason,
                        retry_at: Instant::now() + Duration::from_millis(wait_ms),
                    };
                }
                // This tab is closing, and said its goodbye.
                Said::State(SessionState::Ended {
                    kind: EndKind::Closed,
                    ..
                }) if self.session.as_ref().is_some_and(|s| s.closed()) => {}
                Said::State(SessionState::Ended { kind, message, .. })
                    if self.guest.is_some() && self.worked =>
                {
                    self.guest_over = Some((kind, message));
                }
                Said::State(SessionState::Ended { kind, panel, .. }) => self.end(kind, panel),
                Said::Cursor(cursor) => {
                    self.cursor = Some(cursor);
                    self.cursor_serial += 1;
                }
                Said::Rumble {
                    slot,
                    low,
                    high,
                    ms,
                } => rumble.push(PadWord::Rumble {
                    slot,
                    low,
                    high,
                    ms,
                }),
                Said::PadFeatures {
                    slot,
                    motion,
                    touchpad,
                } => rumble.push(PadWord::Features {
                    slot,
                    motion,
                    touchpad,
                }),
                Said::PadLight {
                    slot,
                    red,
                    green,
                    blue,
                } => rumble.push(PadWord::Light {
                    slot,
                    red,
                    green,
                    blue,
                }),
                Said::Showing(lines) => self.say(lines.into()),
                Said::Sharing {
                    clipboard: shared,
                    files,
                } => {
                    let before = self.allowed.replace((shared, files));
                    // What the clipboard holds now was copied before this
                    // session, or while the host did not share: it is
                    // never handed to the host.
                    self.known_after = clipboard.read_now();
                    if let Some((was, _)) = before
                        && was != shared
                        && self.shares
                    {
                        self.say(says(Moment::ClipboardThere {
                            host: name.clone(),
                            on: shared,
                        }));
                    }
                }
                // Turned off here, or the keyboard went elsewhere, while
                // it was fetched: not taken.
                Said::HostClipboard { .. } if !self.shares || !keyboard => {}
                Said::HostClipboard { text, png } => {
                    let clip = Clip {
                        text,
                        png,
                        withheld: None,
                    };
                    if let Some(ask) = clipboard.apply(clip) {
                        self.known_after = Some(ask);
                    }
                }
                Said::NotCarried { .. } if !self.shares => {}
                Said::NotCarried { why, alone } => {
                    let cleared = alone && keyboard && clipboard.clear_from_host();
                    self.say(says(Moment::HostCopyMissed {
                        host: name.clone(),
                        what: why.what,
                        why: why.reason,
                        cleared,
                        phone: false,
                    }));
                }
                Said::PasteFailed { on_host, why } => {
                    self.say(says(Moment::PasteFailed {
                        host: name.clone(),
                        on_host,
                        why,
                    }));
                }
                Said::Dragged {
                    serial,
                    items,
                    why_not,
                } => self.dragged = Some((serial, items, why_not)),
                Said::FilesProgress(p) => {
                    self.say(pace_client::files_progress_lines(p, name.clone()));
                }
                Said::FilesSent(outcome) => {
                    self.say(pace_client::files_outcome_lines(outcome, name.clone()));
                }
            }
        }
        let Some(session) = self.session.clone() else {
            return rumble;
        };

        // A link that has gone silent says so before QUIC gives up, and
        // the core drops input meanwhile.
        self.quiet = match self.link {
            Link::Up => pace_client::quiet_banner(name.clone(), session.silent_ms()),
            _ => None,
        };
        if self.quiet.is_none() {
            self.quiet_retry = None;
        }

        // Pictures are copied only while the screen is drawn (`show` says
        // so again, and asks for what it missed). Once it has plainly gone
        // from view, the decoder leaves them on the GPU, where it can:
        // nothing is read back that nobody sees.
        let unseen_for = self.drawn_at.elapsed();
        self.frames
            .wanted
            .store(unseen_for < Duration::from_millis(500), Ordering::Relaxed);
        self.control
            .keep_on_gpu
            .store(unseen_for > Duration::from_secs(1), Ordering::Relaxed);
        // A picture nobody sees is sent nothing, so neither the computer
        // nor the link nor this device's decoder works for it: a tab behind
        // another, a window minimized or hidden in the tray. The session
        // stays; shown again, it starts from a keyframe (`show`). Not drawn
        // for `HIDDEN_AFTER`, not half a second: a window that only paints
        // when something changes, or a busy moment, must not read as one
        // hidden, which costs a keyframe each time it is shown again.
        session.set_stream_hidden(self.drawn_at.elapsed() >= HIDDEN_AFTER || minimized);
        // The display the window is on, once the session can hear it.
        if let Some(facts) = self.display_due.take() {
            if let Some(display) = facts.display {
                session.set_display(display[0], display[1]);
            }
            session.set_display_scale(facts.scale);
            session.set_screen_fps(facts.fps);
            if facts.fps > 0 {
                self.refresh_ns = 1_000_000_000 / i64::from(facts.fps);
            }
        }
        self.skipped |= self.saw_unseen();
        // The newest picture due, for the GPU to draw. Paced to the
        // refresh only where the window waits for it, and for a preset
        // that favors motion; each is drawn half a refresh ahead of its
        // turn, and the swap then waits for it.
        let paced = crate::pacing::vsync() && self.refresh_ns > 0 && session.smooth_presents();
        {
            let mut pacer = self.frames.pacer.locked();
            pacer.set_on(paced);
            match crate::pacing::swapped_at() {
                Some(at) if paced => pacer.vsync(at, self.refresh_ns),
                _ => pacer.no_vsync(),
            }
        }
        let lead = if paced { self.refresh_ns / 2 } else { 0 };
        let now_ns = pace_client::pacing_clock_ns();
        let (newest, next) = self.frames.take_due(now_ns + lead);
        if let Some(next) = next {
            let wait = (next - lead - now_ns).max(0) as u64;
            self.frames
                .ctx
                .request_repaint_after(Duration::from_nanos(wait));
        }
        if let Some(picture) = newest {
            let size = picture.planes.size;
            // The size the picture stands for: the host's screen when it
            // sends it smaller (a preset, a rung), so it fills the tab as
            // that screen would. A rung taken mid-session keeps the size
            // it had, so nothing jumps.
            if !picture.meta.reduced || self.full == [0, 0] {
                self.full = match &self.monitors {
                    Some(list) => {
                        let [w, h] = pace_client::monitors::stands_for(
                            list,
                            [size[0] as u32, size[1] as u32],
                        );
                        [w as usize, h as usize]
                    }
                    None => size,
                };
            }
            self.picture = size;
            if let Some(previous) = self.planes.replace(picture.planes) {
                self.frames.give_back(previous);
            }
            // Shown once the window presents it.
            DRAWING
                .locked()
                .push((session.clone(), picture.meta.capture_us));
            self.pictured = true;
            if matches!(self.link, Link::Up) {
                self.live_since.get_or_insert_with(Instant::now);
            }
        }

        // How it is doing, once a second.
        if self.stats_read.elapsed() >= Duration::from_secs(1) {
            self.stats_read = Instant::now();
            let stats = session.stats();
            let said = session.host_said();
            self.blank = (matches!(self.link, Link::Up) && self.quiet.is_none())
                .then(|| session.no_picture(name.clone()))
                .flatten();
            let given_up = stats.frames_given_up;
            if given_up > self.given_up {
                self.troubled_until = Some(Instant::now() + Duration::from_secs(10));
            }
            self.given_up = given_up;
            // The picture turned down, or this device still can't keep up
            // with it: a state, drawn as a mark on the bar and a chip at the
            // picture's corner, never a notice over the picture
            // (`Session::picture_state`). Its label shows for a moment as
            // it begins.
            let live = matches!(self.link, Link::Up) && self.quiet.is_none();
            self.picture_state = live
                .then(|| session.picture_state(self.shown.clone(), "device".into()))
                .flatten();
            if self.picture_state.as_ref().is_some_and(|s| s.cue) {
                self.state_cue_until = Some(
                    Instant::now() + Duration::from_millis(pace_client::state_cue_ms().into()),
                );
            }
            // The picture left the codec Settings asks for: said once, as
            // the window and the phones say it, and kept in More.
            if said.codec_note.is_some() && said.codec_note != self.codec_note_was {
                let note = said.codec_note.clone().unwrap_or_default();
                self.say(vec![format!("{note}.")]);
            }
            self.codec_note_was = said.codec_note.clone();
            // Playing with a picture that favors something else.
            if live
                && (self.mouse_locked || self.notice.is_none())
                && let Some(offer) = session.take_games_offer(self.mouse_locked)
            {
                self.say(vec![offer.text, offer.detail]);
                self.notice_action = Some((NoticeAct::UseGames, offer.button));
            }
            let decoder = self.control.started().map_or("", |s| match s.backend {
                pace_viewer::decode::Backend::Software => "Software",
                _ => "Hardware",
            });
            let shown = pace_client::PictureShown {
                width: self.picture[0] as u32,
                height: self.picture[1] as u32,
                decoder: decoder.to_owned(),
            };
            self.statistics = session.statistics(stats.clone(), self.level(&stats), shown);
            // For measurements: the time from the host's capture to the
            // window presenting the picture.
            tracing::debug!(
                "{name}: {:.0} fps, {:.0} kb/s, capture to shown p50 {:.1} ms p95 {:.1} ms, \
                 round trip {:.1} ms",
                stats.fps,
                stats.video_kbps,
                stats.latency_p50_ms,
                stats.latency_p95_ms,
                stats.rtt_ms
            );
            self.stats = Some(stats);
        }
        // Who else has it open: said when a device arrives or leaves.
        if self.here_read.elapsed() >= Duration::from_millis(250) {
            self.here_read = Instant::now();
            let lines = session.here_now_news(name.clone());
            self.here = session.here_now();
            if !lines.is_empty() {
                self.say(lines);
            }
            // A guest left with nothing to see by what this computer
            // shows now: said once, with what puts it right.
            if let Some(blank) = session.take_guest_blank(name.clone()) {
                self.say(vec![blank.title, blank.detail]);
                self.notice_action = Some((NoticeAct::Guest(blank.fix), blank.fix_label));
            }
        }
        // The computer's monitors, or the one shown, changed.
        if self.monitors_read.elapsed() >= Duration::from_millis(250) {
            self.monitors_read = Instant::now();
            let list = session.monitor_list();
            if let Some(list) = list.filter(|l| self.monitors.as_ref() != Some(l)) {
                let gone = match self.monitors.as_ref().map(|m| &m.shown) {
                    Some(Shown::Monitor(id)) => {
                        list.shown != Shown::Monitor(id.clone())
                            && !list.monitors.iter().any(|m| &m.id == id)
                    }
                    Some(Shown::All) => {
                        self.monitors
                            .as_ref()
                            .is_some_and(|m| m.monitors.len() > list.monitors.len())
                            && list.shown == Shown::All
                    }
                    Some(Shown::Fitted) | None => false,
                };
                if gone {
                    self.say(says(Moment::MonitorGone {
                        host: name.clone(),
                        what: monitors::describe(&list, &list.shown),
                    }));
                }
                // What came of a screen this size, or the privacy screen.
                if let Some(lines) = session.take_privacy_answer(name.clone()) {
                    self.say(lines);
                }
                self.monitors = Some(list);
            }
            // Someone is at the computer: ask before taking its panel.
            if let Some(question) = session.take_main_confirm(name.clone()) {
                self.asking_main = Some(question);
            }
            // What came of an added screen, once the computer answered.
            if let Some(lines) = session.take_screen_answer(name.clone()) {
                self.say(lines);
            }
            // Fit to Window or Actual Size, as chosen for this computer,
            // once it answered with its key.
            if self.live() && !self.size_read {
                self.size_read = true;
                self.size_choice = session.picture_size();
            }
            // How this session opened, said once its picture is up, with
            // its way back.
            if self.live()
                && let Some(said) = session.restored_words(&name)
            {
                let lines = [said.text, said.detail]
                    .into_iter()
                    .filter(|line| !line.is_empty())
                    .collect();
                let action = said
                    .action
                    .map(|a| (NoticeAct::Restored(a), said.action_label));
                self.say(lines);
                self.notice_action = action;
            }
        }

        // The clipboard and the sound follow the keyboard.
        let took = keyboard && !self.had_keyboard;
        if keyboard != self.had_keyboard {
            self.had_keyboard = keyboard;
            session.set_focused(keyboard);
        }
        // Heard while it is the screen in front of a window that shows,
        // whatever window has the keyboard, as in the viewer: a call or a
        // video there goes on while another program is used here.
        self.audio.set_muted(self.muted || !heard);
        if let Some(lines) = self.audio.follow_microphone(&name) {
            self.say(lines);
        }
        if let Some(ask) = self.known_after
            && let Some(digest) = clipboard.settled(ask)
        {
            (self.known, self.known_after) = (digest, None);
        }
        if keyboard
            && self.shares
            && self.live()
            && self.known_after.is_none()
            && matches!(self.allowed, Some((true, _)))
        {
            // What was copied here, or on another computer, since this
            // one last had it.
            if let Some((digest, clip)) = clipboard.look(took)
                && self.known != Some(*digest)
            {
                self.known = Some(*digest);
                let withheld = clip.withheld;
                session.offer_clipboard(clip.clone());
                if let Some(why) = withheld {
                    self.say(says(Moment::CopyTooLarge {
                        host: name.clone(),
                        what: why.what().to_owned(),
                        why: why.reason(),
                        phone: false,
                    }));
                }
            }
        }
        // Its time up, it fades where it is (`draw`), then goes.
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, until)| Instant::now() >= *until + notice_leave())
        {
            self.notice = None;
        }
        rumble
    }
}

/// Tries this computer's decoders and connects. Blocks while it does.
fn start(
    env: &Env,
    rt: &tokio::runtime::Handle,
    what: Open,
    sound: bool,
    bridge: Arc<Bridge>,
    control: Arc<Control>,
    frames: Arc<Frames>,
) -> anyhow::Result<Arc<Session>> {
    use anyhow::Context;
    // The demo tailnet's names mean nothing to the session: give it the
    // address. A guest's comes from its invite, not a name.
    let address = if env.tailnet.is_demo() && what.guest.is_none() {
        rt.block_on((env.resolver())(what.address.clone()))
            .with_context(|| format!("Can't find {}", what.member))?
            .addr
            .to_string()
    } else {
        what.address.clone()
    };
    // What the last run found is offered at once, and the decoders are
    // tried while the computer answers.
    let kept = env
        .paths
        .viewer_key
        .parent()
        .map(|dir| dir.join("decoders.json"));
    let pipeline::Ahead {
        offer:
            pipeline::Offer {
                codecs,
                codecs_444,
                codecs_hw,
                codec_asked,
                scaled_hevc,
                h264_recovery,
                h264_baseline,
            },
        probed: decoders,
        device: _,
    } = pipeline::probe_ahead(Backend::Auto, 4, what.codec, kept)
        .context("Couldn't start the video decoder")?;
    let identity = env
        .paths
        .viewer()
        .context("Couldn't read this device's key")?;
    let remembered = env
        .paths
        .viewer_key
        .parent()
        .map(|dir| monitors::Remembered::new(dir.join("monitors.json")));
    // The tab's size, which its first frame says (a frame or two from
    // now, if it has not yet): the computer hears it in the session's
    // first word, and sends no larger a picture from the start.
    let until = Instant::now() + Duration::from_millis(100);
    while frames.view_ahead.locked().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(4));
    }
    let view = *frames.view_ahead.locked();
    let sink = Decoding::new(control.clone(), decoders, Backend::Auto, 4, {
        move |fresh: Fresh<'_, '_>| frames.take(fresh)
    });
    let session = pace_client::native::connect(
        // A guest's tab key keeps it apart from a fleet computer of the
        // same name; what the session says names the computer.
        if what.guest.is_some() {
            what.member.trim_end_matches(" (Guest)").to_owned()
        } else {
            what.member.clone()
        },
        address,
        ConnectOptions {
            device_name: pace_network::hostname().unwrap_or_else(|| "viewer".to_owned()),
            codecs: Vec::new(),
            hardware_codecs: Vec::new(),
            codecs_444: Vec::new(),
            h264_recovery: false,
            max_fps: 60,
            bitrate_kbps: 0,
            screen_fps: what.screen_fps,
            sound,
            display_width: what.display.map_or(0, |d| d[0]),
            display_height: what.display.map_or(0, |d| d[1]),
            display_scale: what.scale,
            take_over: what.take_over,
            wake: what.wake,
            second_screen: what.second_screen,
            picture: None,
            asked_codec: codec_asked.map(Into::into),
        },
        Native {
            identity: Arc::new(identity),
            fleet: env.paths.fleet.clone(),
            codecs,
            codecs_444,
            codecs_hw,
            scaled_hevc,
            h264_recovery,
            h264_baseline,
            gamepads: true,
            remembered,
            show: None,
            privacy: None,
            any_address: false,
            loss: (0.0, 0.0),
            guest: what.guest.clone(),
            waker: Some(pace_client::native::Waker {
                paths: env.paths.clone(),
                resolver: env.resolver(),
            }),
            agent: None,
        },
        bridge.clone(),
        Box::new(sink),
    );
    if let Some([w, h]) = view {
        session.set_view(w, h);
    }
    control.set_session(&session);
    session.set_clipboard_shared(what.clipboard);
    session.set_claimer(crate::clip::claimer());
    session.set_controller_listener(Some(bridge));
    pace_viewer::metered::follow(&session, false);
    Ok(session)
}
