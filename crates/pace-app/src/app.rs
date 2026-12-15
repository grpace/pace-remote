//! The app's state, its timers, and the frame around every page: the
//! sidebar, notices and banners, and the keyboard shortcuts.

use crate::{
    ops::{self, Action, Env, Event, Problem, Snapshot, Tone},
    tailnet::Device,
    theme::{self, Appearance, Type, size, space},
    titlebar,
    widgets::{self, Icon},
};
use eframe::egui::{self, Key, Margin, Modifiers, Sense, Ui, pos2, vec2};
use pace_client::native::Host as _;
use pace_network::Fingerprint;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::mpsc,
    time::{Duration, Instant},
};

/// What clicking the window's close button (`×`) does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CloseAction {
    /// Hide the window and keep running in the system tray (default).
    #[default]
    Tray,
    /// Quit Pace Remote completely.
    Quit,
}

/// How long an Admin Unlock session stays open for routine fleet edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UnlockDuration {
    /// Ask for confirmation on every fleet change.
    AskEveryTime,
    /// Stay unlocked for 15 minutes (default).
    #[default]
    Minutes15,
    /// Stay unlocked for 1 hour.
    Hour1,
    /// Stay unlocked until Pace Remote quits or Lock is clicked.
    UntilQuit,
}

impl UnlockDuration {
    pub fn to_window(self) -> pace_network::keystore::UnlockWindow {
        use pace_network::keystore::UnlockWindow;
        match self {
            Self::AskEveryTime => UnlockWindow::AskEveryTime,
            Self::Minutes15 => UnlockWindow::Minutes15,
            Self::Hour1 => UnlockWindow::Hour1,
            Self::UntilQuit => UnlockWindow::UntilQuit,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AskEveryTime => "Ask Every Time",
            Self::Minutes15 => "15 Minutes",
            Self::Hour1 => "1 Hour",
            Self::UntilQuit => "Until Pace Remote Quits",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Sessions opened from here share this device's clipboard.
    pub share_clipboard: bool,
    pub appearance: Appearance,
    /// The icon in the tray (the menu bar on a Mac) while the app runs.
    /// Off, closing the window leaves the app running with no icon at all;
    /// opening Pace Remote again brings the window back.
    pub tray_icon: bool,
    /// What closing the window does: keep running in the tray, or quit.
    pub close_action: CloseAction,
    /// How long an Admin Unlock session stays open for routine fleet changes.
    pub unlock_duration: UnlockDuration,
    /// Computers a click opens a terminal on, by name, rather than their
    /// screen: a server with no desktop. The screen is in the menu.
    pub terminal_first: BTreeSet<String>,
    /// When each computer was last opened from here, in Unix seconds.
    pub opened: BTreeMap<String, u64>,
    /// Notices the person dismissed, by name (No Way Back if This Device
    /// Is Lost).
    pub ignored_checks: BTreeSet<String>,
    /// The terminal and Files tabs as they were left, each with the kept
    /// shell or the folder it holds.
    pub tabs: crate::workspace::Remembered,
    /// On a Mac, Option is Alt (Meta) in the terminal, as a shell's
    /// editing keys want, instead of typing its own characters.
    pub option_as_meta: bool,
    /// Where downloads from a Files tab go; the system's Downloads folder
    /// when not chosen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<PathBuf>,
    /// The video codec sessions opened from here ask for.
    pub video_codec: pace_viewer::decode::CodecWanted,
    /// The terminal's text size, as a percentage of the normal size.
    pub terminal_text: u32,
    /// Lines a terminal keeps above its screen.
    pub scrollback: usize,
    /// A program's bell flashes the terminal.
    pub terminal_bell: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            share_clipboard: true,
            appearance: Appearance::default(),
            tray_icon: true,
            close_action: CloseAction::Tray,
            unlock_duration: UnlockDuration::Minutes15,
            terminal_first: BTreeSet::new(),
            opened: BTreeMap::new(),
            ignored_checks: BTreeSet::new(),
            tabs: Default::default(),
            option_as_meta: false,
            download_dir: None,
            video_codec: Default::default(),
            terminal_text: 100,
            scrollback: pace_ssh::terminal::SCROLLBACK,
            terminal_bell: true,
        }
    }
}

/// The app's pages. What opens from a page (a screen, a terminal, a
/// computer's files) is a tab in the strip above them
/// (`crate::workspace`), not a page of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Fleet,
    ThisComputer,
    Settings,
}

impl Page {
    pub const ALL: [Page; 3] = [Page::Fleet, Page::ThisComputer, Page::Settings];

    pub fn name(self) -> &'static str {
        match self {
            Page::Fleet => "Fleet",
            Page::ThisComputer => "This Computer",
            Page::Settings => "Settings",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Page::Fleet => Icon::Fleet,
            Page::ThisComputer => Icon::Desktop,
            Page::Settings => Icon::Settings,
        }
    }
}

pub enum Dialog {
    /// A flow (`crate::flow`): Add, Remove, Make Admin, the recovery
    /// code, a group's name, a computer's Recent Activity.
    Flow(Box<crate::flow::Walk>),
    /// Delete in a Files tab, asked first: what and how many.
    DeleteFiles {
        tab: u64,
        items: Vec<(String, pace_ssh::files::Kind)>,
    },
    /// The kept shells on the fleet's computers, from the New menu.
    KeptShells,
    /// Quick Command Palette (`Ctrl+K` / `Cmd+K`).
    Palette {
        query: String,
        selected: usize,
        focused: bool,
    },
    /// The Keyboard Shortcuts sheet (`crate::help`).
    Shortcuts,
    /// Settings, About: the notices of what Pace Remote is built on
    /// (`crate::acknowledgements`).
    Acknowledgements,
    /// Set Address on a computer: the address being typed, and why the
    /// last one was refused.
    SetAddress {
        member: String,
        address: String,
        error: Option<String>,
    },
    /// Leave the Fleet, while still a member: asked first.
    LeaveFleet,
    /// Closing the window would end what is open: the screens in tabs,
    /// and when it quits (`quit`), or hides on Wayland, which destroys the
    /// window, the terminals and file transfers too. Asked first, with
    /// Keep Open the default.
    ConfirmClose { quit: bool },
    /// Rename on a terminal tab: the tab, and the name being typed.
    RenameShell { tab: u64, name: String },
    /// Quick Look at a file in a Files tab.
    QuickLook {
        tab: u64,
        path: String,
        texture: Option<egui::TextureHandle>,
    },
    /// Upload to the folder a Files tab shows.
    Upload(Box<crate::local_pick::UploadFrom>),
    /// Download To, typed, on a desktop with no system file dialog.
    SaveTo(Box<crate::local_pick::SaveTo>),
    /// A transfer found a name already where it goes.
    Clash {
        job: std::sync::Arc<crate::transfers::Job>,
        all: bool,
    },
}

/// A screen in a window of its own (Pop Out): the viewer this app
/// started, and what it last said of its session.
#[derive(Clone)]
pub struct Session {
    /// Which viewer (`ops::Open::id`).
    pub id: u64,
    pub started: Instant,
    /// What the session is doing, as the viewer said.
    pub state: ops::SessionState,
    /// Since when it has shown a picture, this time.
    pub live_since: Option<Instant>,
    /// The Meter's lit bars and the delay, as the viewer's bar shows them.
    pub meter: Option<(u8, std::time::Duration)>,
    /// Disconnect: stops that viewer.
    pub stop: std::sync::Arc<tokio::sync::Notify>,
    /// Focus: raises its window.
    pub focus: std::sync::Arc<tokio::sync::Notify>,
}

/// A notice: something finished (brand/README.md, "Notice and Banner").
/// How long it stays is the shared core's (`pace_client::kit`).
/// What a notice's one button does.
#[derive(Debug, Clone)]
pub enum NoticeAction {
    /// Walks a flow.
    Flow(pace_client::FlowKind),
    /// Opens this computer's screen again, by its name in the fleet.
    OpenAgain(String),
}

pub struct Notice {
    pub title: String,
    pub detail: String,
    pub tone: Tone,
    pub until: Instant,
    /// How long it stays once nothing holds it; `None`: until it is put
    /// away, answered or withdrawn.
    pub lasts: Option<Duration>,
    /// Which notice it is, while it moves among the others.
    pub id: u64,
    /// What names it, so a later one takes its place; empty for none.
    pub key: String,
    /// Put away or withdrawn: it only fades, and nothing holds it again.
    pub gone: bool,
    /// Its one action: the button's words, and what it does.
    pub action: Option<(String, NoticeAction)>,
}

/// The most notices shown at once: a fourth sends the oldest timed one on.
const NOTICES_AT_ONCE: usize = 3;

impl Notice {
    /// The app's own notice, staying as long as its words take to read.
    pub fn new(title: impl Into<String>, detail: impl Into<String>, tone: Tone) -> Self {
        let (title, detail) = (title.into(), detail.into());
        let ms = pace_client::kit::notice_ms(title.clone(), detail.clone());
        Self::shared(pace_client::flow::KitNotice {
            tone: match tone {
                Tone::Live => pace_client::flow::Tone::Live,
                Tone::Good => pace_client::flow::Tone::Good,
                Tone::Warn => pace_client::flow::Tone::Warning,
                Tone::Bad => pace_client::flow::Tone::Danger,
                Tone::Working => pace_client::flow::Tone::Working,
            },
            title,
            detail,
            ms,
            key: String::new(),
            action: None,
            answers: Vec::new(),
        })
    }

    /// A notice as the shared core made it.
    pub fn shared(notice: pace_client::flow::KitNotice) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        use pace_client::flow::Tone as T;
        let lasts = (notice.ms > 0).then(|| Duration::from_millis(notice.ms.into()));
        Self {
            title: notice.title,
            detail: notice.detail,
            tone: match notice.tone {
                T::Live => Tone::Live,
                T::Good => Tone::Good,
                T::Working => Tone::Working,
                T::Warning => Tone::Warn,
                T::Danger => Tone::Bad,
            },
            // A notice that stays is held a day at a time.
            until: Instant::now() + lasts.unwrap_or(Duration::from_secs(86_400)),
            lasts,
            id: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            key: notice.key,
            gone: false,
            action: notice.action.map(|a| (a.label, NoticeAction::Flow(a.flow))),
        }
    }
}

/// Background refreshes, so each runs once at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Refresh {
    Load,
    Tailnet,
    Probe,
    Doctor,
    HostSettings,
    UpdateCheck,
    Permissions,
}

pub use crate::pads::Pads;

/// Whether the app left the Dock when its window closed (a Mac with the
/// menu bar item showing): it comes back with the window.
static OUT_OF_DOCK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where a Mac's "open it again" goes: the same way as the menu bar's
/// Show.
static REOPEN: std::sync::OnceLock<std::sync::Arc<crate::input::WindowLifecycle>> =
    std::sync::OnceLock::new();

/// The app was opened again, or became active, while it runs: with its
/// window closed to the menu bar, the window comes back.
extern "C" fn reopened() {
    if OUT_OF_DOCK.load(std::sync::atomic::Ordering::Relaxed)
        && let Some(lifecycle) = REOPEN.get()
    {
        lifecycle.dispatch(crate::tray::Choice::Show);
    }
}

pub struct App {
    pub env: Env,
    pub rt: tokio::runtime::Runtime,
    events: mpsc::Receiver<Event>,
    /// What the fleet's root key is asking the person, if it is.
    pub question: Option<crate::presence::Question>,
    pub settings: Settings,
    settings_path: PathBuf,
    pub snap: Option<Snapshot>,
    pub tailnet: Option<Result<Vec<Device>, String>>,
    pub probes: HashMap<Fingerprint, Result<ops::Probe, String>>,
    /// What each computer last said when it answered here, by name.
    pub last_seen: HashMap<String, pace_client::LastSeen>,
    /// Reconnect was pressed, and its check is not back yet.
    pub reconnecting: bool,
    /// This device, for the flows (`crate::flow`); `None` when its key
    /// could not be opened.
    pub device: Option<std::sync::Arc<pace_client::Device>>,
    /// What the flows need of this computer (`crate::desk`).
    pub desk: std::sync::Arc<crate::desk::AppDesk>,
    /// First run, on a device in no fleet: the flow the page draws.
    pub setup: Option<crate::flow::Walk>,
    /// This Computer: the flow the page draws.
    pub this_computer: Option<crate::flow::Walk>,
    /// The component gallery, in place of every page, when the app was
    /// started with `PACE_GALLERY=1` (docs/development.md, "The Component
    /// Gallery"); never reached from the app itself.
    pub gallery: Option<Option<crate::flow::Walk>>,
    /// Flows with nothing to draw, while they run: with the computer one
    /// is waking.
    pub quiet: Vec<(Option<String>, crate::flow::Walk)>,
    /// Flows whose dialog closed that still listen for something the
    /// person must answer: Invite a Guest while an invite asks first.
    pub listening: Vec<crate::flow::Walk>,
    /// What the Fleet page's own buttons start, and what it says for as
    /// long as it is true: read with the fleet.
    pub fleet_menu: Option<pace_client::FleetMenu>,
    pub fleet_notices: Vec<pace_client::FleetNotice>,
    /// The name to offer at first run: the one this machine had in the
    /// fleet it left. And whether it joins again at once (Join Again).
    pub rejoin_as: Option<String>,
    pub rejoin_now: bool,
    /// A guest's visit ended here: what to say, and the invite's link for
    /// Join Again. Shown in place of first-run setup until put away.
    pub visit_ended: Option<(pace_client::VisitEnded, String)>,
    pub page: Page,
    pub dialog: Option<Dialog>,
    pub busy: HashSet<Action>,
    /// The last outcome of each action, for the place that started it.
    pub outcomes: HashMap<Action, Result<String, Problem>>,
    pub notices: Vec<Notice>,
    /// What failed, shown as a banner at the top of the page until
    /// dismissed: errors are not notices.
    pub problem: Option<Problem>,
    pub search: String,
    pub focus_search: bool,
    /// Members whose screen is in a window of its own.
    pub sessions: HashMap<String, Session>,
    /// Members being woken now.
    pub waking: HashSet<String>,
    /// How the last session that did not end by choice ended, until
    /// dismissed.
    pub last_ending: Option<(String, Problem)>,
    /// A computer this app could not open because as many devices have
    /// its screen open as can: the computer, and the roster's names for
    /// them. Shown with Disconnect Others until dismissed or acted on.
    pub in_use: Option<(String, String)>,
    /// A computer whose session from here another device disconnected: the
    /// computer, and that device's name. Shown with Open Again.
    pub taken_over: Option<(String, String)>,
    /// Whether the window had the focus last frame: coming back to it
    /// checks the computers again, so a card says who has one now.
    was_focused: bool,
    /// The middle of this window in the desktop's coordinates, where the
    /// window system says (not on Wayland): a screen popped out or made
    /// full screen opens on the same monitor.
    pub window_middle: Option<(i32, i32)>,
    /// This machine's update state.
    pub update_check: Option<Result<ops::UpdateCheck, String>>,
    /// The tray icon (the menu bar's on a Mac), while there is one.
    tray: Option<crate::tray::Tray>,
    /// The window is hidden in the tray: closing it keeps the app running.
    pub hidden: bool,
    /// Quit was chosen: closing is not kept in the tray.
    quitting: bool,
    /// Computer requested from the tray before the fleet snapshot/probes loaded
    /// (for example immediately after restoring from the Wayland tray).
    pending_open: Option<String>,
    /// Guards against overlapping tray Start/Stop Sharing transitions.
    toggling_share: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// What is open: screens, terminals and files, as tabs.
    pub work: crate::workspace::Workspace,
    /// The keys and the pointer the screens take, shared with the event
    /// loop.
    pub taps: std::sync::Arc<crate::input::Taps>,
    /// This device's clipboard, for the screen that has the keyboard.
    pub clipboard: crate::clip::Clipboard,
    /// This computer's game controllers, once a screen has been opened.
    pub pads: Option<Pads>,
    refreshing: HashSet<Refresh>,
    last: HashMap<Refresh, Instant>,
    /// Files dropped on the window under Wayland, which winit does not
    /// take there.
    #[cfg(target_os = "linux")]
    wayland_drops: Option<crate::wayland_drop::Drops>,
}

impl App {
    /// What a person reads as the member `name`'s name: what they typed
    /// ("Family PC"), else `name`. `name` stays what opens it.
    pub fn shown_of(&self, name: &str) -> String {
        self.snap
            .as_ref()
            .and_then(|s| s.members.iter().find(|m| m.name.eq_ignore_ascii_case(name)))
            .map_or_else(|| name.to_owned(), |m| m.shown().to_owned())
    }
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        paths: pace_cli::Paths,
        tailnet: crate::tailnet::Source,
        taps: std::sync::Arc<crate::input::Taps>,
        lifecycle: std::sync::Arc<crate::input::WindowLifecycle>,
    ) -> anyhow::Result<Self> {
        // The window the screens are in, for the event loop.
        taps.set_window(cc.winit_window());
        // The local network is looked at from the start: a computer there
        // has answered by the time one is opened (`pace_client`'s `ways`).
        pace_network::lan::look();
        // The touch settings and the touch controller's layouts, shared
        // with the viewer's window: in its data folder.
        crate::input::init_touch(
            paths
                .viewer_key
                .parent()
                .unwrap_or(std::path::Path::new(".")),
        );
        // The screens' way to the GPU for their pictures (wgpu only).
        #[cfg(not(target_os = "linux"))]
        crate::screen::install_picture(cc);
        theme::install_fonts(&cc.egui_ctx);
        cc.egui_ctx.add_plugin(crate::corners::Continuous);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()?;
        let app_dir = ops::app_dir(paths.data_dir.as_deref());
        let settings_path = app_dir.join("settings.json");
        let settings: Settings = std::fs::read(&settings_path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        crate::motion::watch(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx, settings.appearance);
        crate::workspace::set_terminal_text(settings.terminal_text);
        pace_ssh::terminal::set_scrollback(settings.scrollback);
        crate::shell::set_bell(settings.terminal_bell);
        pace_network::keystore::set_unlock_window(settings.unlock_duration.to_window());
        let (tx, rx) = mpsc::channel();
        // The fleet's root key asks for its person through this app.
        pace_network::keystore::set_asker(std::sync::Arc::new(crate::presence::AppAsker {
            events: tx.clone(),
            ctx: cc.egui_ctx.clone(),
            interface: std::thread::current().id(),
        }));
        lifecycle.set_active(tx.clone(), cc.egui_ctx.clone());
        let stashed_tray = lifecycle.take_tray();
        let env = Env {
            paths,
            tailnet,
            events: tx,
            ctx: cc.egui_ctx.clone(),
            log_dir: app_dir.join("logs"),
            demo_host: Default::default(),
            lifecycle,
        };
        let desk = crate::desk::AppDesk::new(env.clone(), rt.handle().clone());
        let device = match pace_client::native::device(desk.clone()) {
            Ok(device) => Some(device),
            Err(e) => {
                tracing::warn!("the flows cannot run: {e}");
                None
            }
        };
        let mut app = Self {
            rt,
            events: rx,
            question: None,
            settings,
            settings_path,
            snap: None,
            tailnet: None,
            probes: HashMap::new(),
            last_seen: HashMap::new(),
            reconnecting: false,
            waking: HashSet::new(),
            device,
            desk,
            setup: None,
            this_computer: None,
            gallery: std::env::var_os("PACE_GALLERY")
                .is_some_and(|v| v == "1")
                .then_some(None),
            quiet: Vec::new(),
            listening: Vec::new(),
            fleet_menu: None,
            fleet_notices: Vec::new(),
            rejoin_as: None,
            rejoin_now: false,
            visit_ended: None,
            page: Page::Fleet,
            dialog: None,
            busy: HashSet::new(),
            outcomes: HashMap::new(),
            notices: Vec::new(),
            problem: None,
            search: String::new(),
            focus_search: false,
            sessions: HashMap::new(),
            last_ending: None,
            in_use: None,
            taken_over: None,
            was_focused: true,
            window_middle: None,
            update_check: None,
            tray: stashed_tray,
            hidden: false,
            quitting: false,
            pending_open: None,
            toggling_share: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            work: Default::default(),
            taps,
            clipboard: Default::default(),
            pads: None,
            refreshing: HashSet::new(),
            last: HashMap::new(),
            #[cfg(target_os = "linux")]
            wayland_drops: crate::wayland_drop::Drops::start(cc),
            env,
        };
        app.show_tray();
        crate::tray::answer_again(&app.env, &app_dir);
        // A Mac opens a running app again with an event, not a second
        // process: its window comes back as it does from the menu bar.
        let _ = REOPEN.set(app.env.lifecycle.clone());
        pace_sign::opened::on_reopen(reopened);
        // A service left starting another copy of Pace Remote moves to
        // this one.
        app.rt.spawn(ops::follow_service(app.env.clone()));
        // An AppImage that was moved since it was added to the launcher,
        // or since sharing was turned on: say so at once, where it is
        // put right.
        #[cfg(target_os = "linux")]
        if let Ok(status) = pace_cli::launcher::status()
            && status.stale()
            && status.appimage
        {
            app.notice_tone(
                "This file was moved",
                "The launcher still opens it from where it was. Choose Point It Here \
                 on This Computer.",
                ops::Tone::Warn,
            );
        }
        // The last run ended in a bug.
        if let Some(problem) = crate::crash::take(true) {
            app.fail(problem);
        }
        Ok(app)
    }

    /// Changes Appearance: at once, and remembered.
    pub fn set_appearance(&mut self, ctx: &egui::Context, change: impl FnOnce(&mut Appearance)) {
        change(&mut self.settings.appearance);
        theme::apply(ctx, self.settings.appearance);
        self.save_settings();
    }

    pub fn save_settings(&self) {
        if let Some(dir) = self.settings_path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(&self.settings) {
            let _ = std::fs::write(&self.settings_path, json);
        }
    }

    /// Starts a long action unless it is already running.
    pub fn start<F>(&mut self, action: Action, job: impl FnOnce(Env) -> F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if self.busy.insert(action) {
            self.outcomes.remove(&action);
            self.rt.spawn(job(self.env.clone()));
        }
    }

    pub fn spawn<F>(&self, job: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.rt.spawn(job);
    }

    /// A notice: something finished. It carries the quiet check.
    pub fn notify(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.notice_tone(title, detail, Tone::Good);
    }

    /// A notice that something is live now (joined, awake, still running):
    /// the green lamp, which means only that.
    pub fn notify_live(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.notice_tone(title, detail, Tone::Live);
    }

    pub fn notice_tone(&mut self, title: impl Into<String>, detail: impl Into<String>, tone: Tone) {
        if tone == Tone::Bad {
            self.problem = Some(Problem::new(title, detail));
            return;
        }
        self.push_notice(Notice::new(title, detail, tone));
    }

    /// A notice the shared core made (a flow's).
    pub fn show_notice(&mut self, notice: pace_client::flow::KitNotice) {
        self.push_notice(Notice::shared(notice));
    }

    /// Takes back the notice with this key, if it still shows: it fades
    /// where it is, and nothing later brings it back.
    pub fn withdraw_notice(&mut self, key: &str) {
        let now = Instant::now();
        for n in self
            .notices
            .iter_mut()
            .filter(|n| n.key == key && n.until > now)
        {
            n.until = now;
            n.gone = true;
        }
    }

    /// A notice takes the place of one with its key, and a fourth sends
    /// the oldest timed one on its way.
    pub(crate) fn push_notice(&mut self, notice: Notice) {
        let now = Instant::now();
        if !notice.key.is_empty() {
            self.notices.retain(|n| n.key != notice.key);
        }
        self.notices.push(notice);
        let showing: Vec<u64> = self
            .notices
            .iter()
            .filter(|n| n.until > now)
            .map(|n| n.id)
            .collect();
        if showing.len() > NOTICES_AT_ONCE
            && let Some(oldest) = self
                .notices
                .iter_mut()
                .find(|n| n.until > now && n.lasts.is_some())
        {
            oldest.until = now;
        }
    }

    /// What failed: a banner at the top of the page.
    pub fn fail(&mut self, problem: Problem) {
        self.problem = Some(problem);
    }

    fn due(&self, what: Refresh, every: Duration) -> bool {
        !self.refreshing.contains(&what)
            && self.last.get(&what).is_none_or(|t| t.elapsed() >= every)
    }

    fn begin(&mut self, what: Refresh) {
        self.refreshing.insert(what);
        self.last.insert(what, Instant::now());
    }

    /// Forces a refresh on the next frame.
    pub fn refresh_soon(&mut self, what: &[RefreshKind]) {
        for w in what {
            self.last.remove(&match w {
                RefreshKind::Doctor => Refresh::Doctor,
                RefreshKind::Probe => Refresh::Probe,
                RefreshKind::HostSettings => Refresh::HostSettings,
                RefreshKind::UpdateCheck => Refresh::UpdateCheck,
            });
        }
    }

    /// Reconnect, over a fleet that doesn't answer: checks them now. The
    /// button says so until that check is back.
    pub fn reconnect_fleet(&mut self) {
        self.reconnecting = true;
        self.refresh_soon(&[RefreshKind::Probe]);
    }

    /// Starts whichever background refreshes are due.
    fn tick(&mut self) {
        if self.due(Refresh::Load, Duration::from_secs(3)) {
            self.begin(Refresh::Load);
            let env = self.env.clone();
            self.rt.spawn_blocking(move || env.reload());
        }
        if self.due(Refresh::Tailnet, Duration::from_secs(5)) {
            self.begin(Refresh::Tailnet);
            self.rt.spawn(ops::tailnet(self.env.clone()));
        }
        let Some(snap) = &self.snap else { return };
        // A machine the fleet removed has nothing to check there: every
        // member turns it away.
        if snap.removal.is_some() {
            return;
        }
        let in_fleet = snap.fleet_id.is_some();
        let hosts = snap.members.iter().any(|m| m.host.is_some());
        let this_is_host = snap.members.iter().any(|m| {
            m.host.is_some()
                && ((snap.host_key.is_some() && m.host == snap.host_key)
                    || (snap.viewer_key.is_some() && m.viewer == snap.viewer_key))
        });
        if in_fleet
            && hosts
            && self.due(
                Refresh::Probe,
                Duration::from_millis(pace_client::kit::check_every_ms().into()),
            )
        {
            self.begin(Refresh::Probe);
            self.rt
                .spawn(ops::probe(self.env.clone(), self.device.clone()));
        }
        // The permissions, for Settings' row and the Fleet page's notice:
        // the host's while this computer shares, and the app's own.
        if in_fleet && self.due(Refresh::Permissions, Duration::from_secs(60)) {
            self.last.insert(Refresh::Permissions, Instant::now());
            // Not only while this computer is in the roster as a host: a
            // host sharing it is measured either way, and one that shares
            // nothing says so (no rows).
            self.desk.host.recheck_permissions();
            if let Some(device) = &self.device {
                device.set_permissions(crate::permissions::measure());
            }
        }
        let here = in_fleet && self.page == Page::ThisComputer && !self.hidden;
        self.desk
            .host
            .visible
            .store(here, std::sync::atomic::Ordering::Relaxed);
        // Check Again (or periodic quiet permission recheck) on This Computer.
        if here
            && self
                .desk
                .host
                .recheck
                .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.refresh_soon(&[RefreshKind::Doctor, RefreshKind::HostSettings]);
        }
        if here && self.due(Refresh::Doctor, Duration::from_secs(30)) {
            self.begin(Refresh::Doctor);
            self.rt.spawn(ops::doctor(self.env.clone()));
        }
        let tray_host = in_fleet && self.tray.is_some() && this_is_host;
        let host_settings_every = if here {
            Some(Duration::from_secs(5))
        } else if tray_host {
            Some(Duration::from_secs(15))
        } else {
            None
        };
        if let Some(every) = host_settings_every
            && self.due(Refresh::HostSettings, every)
        {
            self.begin(Refresh::HostSettings);
            self.rt.spawn(ops::host_settings(self.env.clone()));
        }
        // Reading the channel's manifest goes over the network: once when
        // Settings opens, and on Check for Updates.
        if self.page == Page::Settings
            && !self.hidden
            && self.due(Refresh::UpdateCheck, Duration::from_secs(3600))
        {
            self.begin(Refresh::UpdateCheck);
            self.rt.spawn(ops::update_check(self.env.clone()));
        }
    }

    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Loaded(snap) => {
                    self.refreshing.remove(&Refresh::Load);
                    self.snap = Some(*snap);
                    self.last_seen = pace_client::last_seen::all(self.env.paths.fleet.path());
                    // What the Fleet page offers and says follows the
                    // fleet as it is now.
                    if let Some(device) = &self.device {
                        self.fleet_menu = Some(device.fleet_menu());
                        self.fleet_notices = device.fleet_notices();
                    }
                    self.try_pending_open(false);
                }
                // A question waiting when another comes is dropped: its
                // asker hears no, and the newest is the one shown.
                Event::Ask(ask, reply) => {
                    self.question = Some(crate::presence::Question::new(ask, reply));
                }
                Event::Tailnet(devices) => {
                    self.refreshing.remove(&Refresh::Tailnet);
                    self.desk.heard_tailnet(&devices);
                    self.tailnet = Some(devices);
                }
                Event::Probed(answers) => {
                    self.refreshing.remove(&Refresh::Probe);
                    self.reconnecting = false;
                    self.probes = answers;
                    // A guest knocking at one of the fleet's computers.
                    if let Some(device) = self.device.clone() {
                        let ctx = self.env.ctx.clone();
                        for effect in device.knocks_heard() {
                            self.effect(&ctx, effect);
                        }
                    }
                    self.last_seen = pace_client::last_seen::all(self.env.paths.fleet.path());
                    self.try_pending_open(true);
                }
                Event::Doctor(result) => {
                    self.refreshing.remove(&Refresh::Doctor);
                    self.desk.host.heard_doctor(&result);
                }
                Event::Permissions(said) => self.desk.host.heard_permissions(said),
                Event::Say(title, detail, tone) => self.notice_tone(title, detail, tone),
                Event::KeptRenamed(member, new, result) => match result {
                    Ok(()) => {}
                    Err(why) => self.notice_tone(
                        format!("Couldn't rename it to {new} on {member}"),
                        why,
                        ops::Tone::Bad,
                    ),
                },
                Event::HostSettings(result) => {
                    self.refreshing.remove(&Refresh::HostSettings);
                    self.desk.host.heard_settings(&result);
                }
                Event::Tray(choice) => self.tray_choice(choice),
                Event::Picked(pick, chosen) => self.picked(pick, chosen),
                Event::NoChooser(pick) => self.no_chooser(pick),
                Event::UpdateCheck(result) => {
                    self.refreshing.remove(&Refresh::UpdateCheck);
                    self.update_check = Some(result);
                }
                Event::ViewerClosed {
                    member,
                    id,
                    problem,
                } => {
                    // A viewer replaced by a newer one says nothing more.
                    if self.sessions.get(&member).is_none_or(|s| s.id != id) {
                        continue;
                    }
                    self.sessions.remove(&member);
                    if let Some(problem) = problem {
                        // The fleet page shows it as a banner by its
                        // sessions.
                        self.last_ending = Some((member.clone(), problem));
                    }
                }
                Event::InUse { member, holder } => {
                    self.sessions.remove(&member);
                    self.in_use = Some((member, holder));
                    self.refresh_soon(&[RefreshKind::Probe]);
                }
                Event::TakenOver { member, id, by } => {
                    if self.sessions.get(&member).is_some_and(|s| s.id == id) {
                        self.sessions.remove(&member);
                    }
                    self.taken_over = Some((member, by));
                    self.refresh_soon(&[RefreshKind::Probe]);
                }
                Event::Docked { member, id } => {
                    if self.sessions.get(&member).is_some_and(|s| s.id == id) {
                        self.sessions.remove(&member);
                    }
                    if let Some(member) = self.member(&member) {
                        self.show_window();
                        self.open(&member);
                    }
                }
                // Guests… in a window this app started: Invite a Guest
                // for that computer, in this window, brought forward.
                Event::Session {
                    member,
                    news: ops::SessionNews::Guests,
                    ..
                } => {
                    self.show_window();
                    self.start_flow(pace_client::FlowKind::InviteGuest { computer: member });
                }
                Event::Session { member, id, news } => {
                    // Every card should know who has it now.
                    if let ops::SessionNews::State(ops::SessionState::TakenOver(_)) = &news {
                        self.refresh_soon(&[RefreshKind::Probe]);
                    }
                    if let Some(session) = self.sessions.get_mut(&member).filter(|s| s.id == id) {
                        match news {
                            ops::SessionNews::State(state) => {
                                match state {
                                    ops::SessionState::Live => {
                                        session.live_since.get_or_insert_with(Instant::now);
                                    }
                                    ops::SessionState::Connecting
                                    | ops::SessionState::AskingOwner(_) => {}
                                    _ => {
                                        session.live_since = None;
                                        session.meter = None;
                                    }
                                }
                                session.state = state;
                            }
                            ops::SessionNews::Meter(bars, delay) => {
                                session.meter = Some((bars, delay));
                            }
                            ops::SessionNews::Guests => {}
                        }
                    }
                }
                Event::Done(action, result) => self.done(action, result),
                Event::Note {
                    title,
                    detail,
                    tone,
                } => self.notice_tone(title, detail, tone),
            }
        }
    }

    fn done(&mut self, action: Action, result: Result<String, Problem>) {
        self.busy.remove(&action);
        match action {
            Action::ProtectKey => match &result {
                // Said already, as a warning (`ops::protect_key`).
                Ok(message) if message.is_empty() => {}
                Ok(message) => self.notify("Fleet key protected", message.clone()),
                Err(p) => self.fail(p.clone()),
            },
            Action::UpdateThis => match &result {
                Ok(message) => self.notify("Updated", message.clone()),
                Err(p) => self.fail(p.clone()),
            },
            Action::UpdateAuto => {
                if let Err(p) = &result {
                    self.fail(p.clone());
                }
            }
            // Leaving lands on first run, with the ways to join.
            Action::LeaveFleet => {
                if let Ok(message) = &result {
                    self.page = Page::Fleet;
                    self.problem = None;
                    self.setup = None;
                    self.notify("You left the fleet", message.clone());
                }
            }
        }
        self.outcomes.insert(action, result);
    }

    /// The devices on the tailnet, or none when there is no list.
    pub fn devices(&self) -> &[Device] {
        match &self.tailnet {
            Some(Ok(devices)) => devices,
            _ => &[],
        }
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        // The page comes to the front; the tabs stay in their strip.
        self.work.open = false;
        if page == Page::ThisComputer {
            self.refresh_soon(&[RefreshKind::Doctor, RefreshKind::HostSettings]);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum RefreshKind {
    Doctor,
    Probe,
    HostSettings,
    UpdateCheck,
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        if let Some(drops) = &self.wayland_drops {
            drops.feed(raw);
        }
        // A screen has the keyboard: every key is its computer's, sent
        // from the event loop as it arrived (`crate::input`), and none is
        // the app's own widgets' to act on.
        if self.taps.keys_taken() {
            raw.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::Key { .. }
                        | egui::Event::Text(_)
                        | egui::Event::Copy
                        | egui::Event::Cut
                        | egui::Event::Paste(_)
                        | egui::Event::Ime(_)
                )
            });
            // Nor a modifier it holds: a wheel turned with Ctrl down is
            // the computer's, not the app's zoom.
            for e in &mut raw.events {
                match e {
                    egui::Event::ModifiersChanged(modifiers)
                    | egui::Event::MouseWheel { modifiers, .. } => {
                        *modifiers = egui::Modifiers::NONE;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Runs whether the window shows or is hidden in the tray: the
    /// background work, the tray's menu, and closing into the tray.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(problem) = crate::crash::take(false) {
            self.fail(problem);
        }
        if self.taps.window().is_none() {
            self.taps.set_window(frame.winit_window());
        }
        if crate::motion::changed() {
            theme::apply(ctx, self.settings.appearance);
        }
        self.drain();
        self.pump_flows(ctx);
        // A link a Mac handed the app while it runs, or as it started.
        if let Some(link) = pace_sign::opened::take() {
            self.show_window();
            self.open_link(&link);
        }
        self.tick();
        self.window_middle = window_middle(ctx);
        self.poll_screens(ctx);
        self.keep_in_tray(ctx);
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // What closed screens left on the GPU.
        crate::screen::sweep_pictures(&ctx);
        // A person coming back to the window looks at the cards: they are
        // checked at once, not at the next of the every-ten-seconds probes,
        // so one says Open on laptop the moment it matters.
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !std::mem::replace(&mut self.was_focused, focused) {
            self.refresh_soon(&[RefreshKind::Probe]);
        }
        self.was_focused = focused;
        // Full Screen shows one screen alone: it ends with what it shows.
        self.follow_full_screen(&ctx);
        let full = self.work.full.is_some();
        let p = theme::palette(&ctx);
        {
            let window = self.taps.window();
            titlebar::update(&ctx, window.as_deref());
        }
        // The screens without a sidebar have the title bar's row alone,
        // unless a guest's tab makes it the open strip.
        let guest_tabs = matches!(&self.snap, Some(s) if s.removal.is_none() && s.fleet_id.is_none())
            && !self.work.tabs.is_empty();
        if !guest_tabs
            && !matches!(&self.snap, Some(s) if s.removal.is_none() && s.fleet_id.is_some())
        {
            titlebar::bare_row(ui);
        }

        match &self.snap {
            None => {
                // Nothing for the first second, then what it is doing
                // (brand/README.md, "States").
                let waited = ctx.input(|i| i.time);
                egui::CentralPanel::no_frame()
                    .frame(
                        egui::Frame::new()
                            .fill(p.background)
                            .inner_margin(Margin::same(space::S8 as i8)),
                    )
                    .show(ui, |ui| {
                        if waited >= 1.0 {
                            widgets::working(ui, "Opening your fleet…");
                        }
                    });
                if waited < 1.0 {
                    ctx.request_repaint_after(Duration::from_secs_f64(1.0 - waited));
                }
            }
            // Removed from its fleet: what happened, and the ways on, in
            // place of a fleet it can no longer reach.
            Some(snap) if snap.removal.is_some() => {
                let removal = snap.removal.clone().expect("checked");
                egui::CentralPanel::no_frame()
                    .frame(
                        egui::Frame::new()
                            .fill(p.background)
                            .inner_margin(Margin::same(space::S8 as i8)),
                    )
                    .show(ui, |ui| {
                        widgets::scroll("removed").show(ui, |ui| self.removed(ui, &removal));
                    });
                self.recovery_outside_fleet(&ctx);
            }
            Some(snap) if snap.fleet_id.is_none() => {
                // A device in no fleet can still be someone's guest: its
                // screen is a tab like any other, with the first page
                // behind it.
                if guest_tabs {
                    self.tab_keys(&ctx);
                    if !full {
                        self.strip_panel(ui);
                    }
                }
                if guest_tabs && self.work.open {
                    egui::CentralPanel::no_frame()
                        .frame(egui::Frame::new().fill(p.sunken))
                        .show(ui, |ui| self.tab_body(ui));
                } else {
                    egui::CentralPanel::no_frame()
                        .frame(
                            egui::Frame::new()
                                .fill(p.background)
                                .inner_margin(Margin::same(space::S8 as i8)),
                        )
                        .show(ui, |ui| {
                            widgets::scroll("setup").show(ui, |ui| self.first_run(ui));
                        });
                }
                if guest_tabs {
                    self.dialogs(&ctx);
                } else {
                    self.recovery_outside_fleet(&ctx);
                }
            }
            Some(_) => {
                self.help_key(&ctx);
                self.tab_keys(&ctx);
                self.shortcuts(&ctx);
                // A screen in front takes the sidebar's room: its rail.
                let screen_in_front = self.work.open
                    && self
                        .work
                        .tabs
                        .get(self.work.selected)
                        .is_some_and(|t| t.kind() == crate::workspace::Kind::Screen);
                ctx.data_mut(|d| {
                    d.insert_temp(egui::Id::unique("screen-in-front"), screen_in_front)
                });
                let pad = space::S3;
                // In Full Screen the screen is all there is: no sidebar,
                // no strip.
                if !full {
                    egui::Panel::left("nav")
                        .exact_size(sidebar_width(&ctx).1)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(
                            egui::Frame::new()
                                .fill(p.sunken)
                                // Its first row is the title bar's.
                                .inner_margin(Margin {
                                    left: pad as i8,
                                    right: pad as i8,
                                    top: 0,
                                    bottom: pad as i8,
                                }),
                        )
                        .show(ui, |ui| self.sidebar(ui));
                    self.strip_panel(ui);
                }
                let front = self.work.open && !self.work.tabs.is_empty();
                egui::CentralPanel::no_frame()
                    .frame(egui::Frame::new().fill(p.sunken))
                    .show(ui, |ui| {
                        // A tab in front takes the page's place.
                        if front {
                            return self.tab_body(ui);
                        }
                        ui.painter().rect_filled(
                            ui.max_rect(),
                            titlebar::BODY_CORNER,
                            p.background,
                        );
                        widgets::scroll(("page", self.page as u8)).show(ui, |ui| {
                            let room = ui.available_width();
                            let side = space::S10;
                            let width = (room - side * 2.0).clamp(0.0, size::PAGE_MAX);
                            let left = ((room - width) / 2.0).max(side.min(room / 2.0));
                            ui.add_space(space::S8);
                            ui.horizontal(|ui| {
                                ui.add_space(left);
                                ui.vertical(|ui| {
                                    ui.set_width(width);
                                    ui.spacing_mut().item_spacing.y = space::S2;
                                    self.problem_banner(ui);
                                    if self.gallery.is_some() {
                                        self.gallery_page(ui);
                                    } else {
                                        match self.page {
                                            Page::Fleet => self.fleet_page(ui),
                                            Page::ThisComputer => self.this_computer(ui),
                                            Page::Settings => self.settings_page(ui),
                                        }
                                    }
                                });
                            });
                            ui.add_space(space::S10);
                        });
                    });
                self.dialogs(&ctx);
            }
        }
        // What is on the title bar's row, after the page: Tab reaches the
        // sidebar, then the page, then the row, as they read.
        self.strip_controls(&ctx);
        titlebar::bare_row_controls(&ctx, &self.taps);
        // Over every page, first run included: creating a fleet asks too.
        self.passphrase_question(&ctx);
        widgets::large_overlay(&ctx);
        self.show_notices(&ctx);
        titlebar::edges(&ctx);
        // Where the screens were drawn in this frame, and which has the
        // keyboard: none, when none was drawn.
        self.taps.set_target(self.work.take_target());
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    /// Quitting: every screen says goodbye to its computer, which then
    /// frees it at once instead of after its idle timeout, and lets go of
    /// its decoder before the program exits.
    /// (eframe's OpenGL renderer, which the app uses on Linux, hands its
    /// context to this; its other renderer hands nothing.)
    #[cfg(target_os = "linux")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.close_screens();
    }

    #[cfg(not(target_os = "linux"))]
    fn on_exit(&mut self) {
        self.close_screens();
    }
}

impl App {
    /// Starts reading this computer's game controllers, when the first
    /// screen opens. Without SDL's gamepad layer the app goes on with
    /// none.
    pub fn start_controllers(&mut self) {
        if self.pads.is_none() {
            self.pads = Pads::start(&self.env.ctx);
        }
    }

    /// Gives the controllers to the screen that has the keyboard (`on`,
    /// its tab's id), and acts on what its host said of them.
    pub fn controllers(&mut self, on: Option<u64>, words: Vec<pace_viewer::gamepad::PadWord>) {
        let Some(pads) = &mut self.pads else {
            return;
        };
        self.work.pads_on = on;
        let now = self
            .work
            .tabs
            .iter()
            .find(|t| Some(t.id) == on)
            .and_then(|tab| tab.screen())
            .and_then(|screen| Some((screen.session.clone()?, screen.live())));
        for text in pads.play(now, words) {
            self.push_notice(Notice::new("Game Controller", text, Tone::Good));
        }
    }

    /// Opens the Command Palette dialog if no other dialog is active.
    pub fn open_palette(&mut self) {
        if self.dialog.is_none() {
            self.dialog = Some(Dialog::Palette {
                query: String::new(),
                selected: 0,
                focused: false,
            });
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() {
            return;
        }
        // The terminal keeps every key but its few
        // (workspace::app_modifiers), and a screen every key.
        if self.work.focused(ctx) || self.taps.keys_taken() {
            return;
        }
        for page in Page::ALL {
            let key = match page {
                Page::Fleet => Key::Num1,
                Page::ThisComputer => Key::Num2,
                Page::Settings => Key::Num3,
            };
            if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)) {
                self.go(page);
            }
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            self.go(Page::Fleet);
            self.focus_search = true;
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::K)) {
            self.open_palette();
        }
    }

    /// The tray icon, as Settings has it: shown, or gone.
    pub fn show_tray(&mut self) {
        self.tray = if self.settings.tray_icon {
            self.tray
                .take()
                .or_else(|| crate::tray::Tray::new(&self.env))
        } else {
            None
        };
    }

    /// Whether the tray icon is showing (Settings says why not).
    pub fn tray_shown(&self) -> bool {
        self.tray.is_some()
    }

    /// Closing the window keeps the app running in the tray (when configured
    /// to), or with no icon when Settings hid it. Where the tray was wanted
    /// but the desktop has none, or when Settings says Quit Pace Remote,
    /// closing quits. The tray's menu follows the computers.
    fn keep_in_tray(&mut self, ctx: &egui::Context) {
        let to_tray = self.settings.close_action == CloseAction::Tray
            && (self.tray.is_some() || !self.settings.tray_icon);
        if !self.quitting && ctx.input(|i| i.viewport().close_requested()) {
            // The window's close, Alt+F4 meant for a computer, Cmd+W: what
            // would end is asked about first, the same on every system.
            let (computers, transfers) = self.closing_ends(!to_tray);
            if !computers.is_empty() || transfers > 0 {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.dialog = Some(Dialog::ConfirmClose { quit: !to_tray });
            } else if to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hide(ctx);
            }
        }
        if let Some(tray) = &mut self.tray {
            tray.follow_sign();
        }
        if self.tray.is_some() {
            let rows = self.rows();
            let self_host = rows
                .iter()
                .find(|r| r.me && r.computer)
                .map(|r| r.member.name.clone());
            let sharing = self_host.as_ref().map(|_| {
                let f = self.desk.host.facts();
                f.demo.unwrap_or(false) || f.running.is_some()
            });
            let can_manage = self.snap.as_ref().is_some_and(|s| s.admin);
            let items = rows
                .into_iter()
                .filter(|r| r.computer && !r.me)
                .map(|r| crate::tray::Item {
                    enabled: r.openable()
                        && (r.status.answers() || r.status.in_session() || r.can_wake()),
                    word: r.shown(false).1,
                    name: r.member.name,
                })
                .collect();
            if let Some(tray) = &mut self.tray {
                tray.set_state(crate::tray::TrayState {
                    items,
                    sharing,
                    can_manage,
                    self_host,
                });
            }
        }
    }

    /// Hides the window. On Linux Wayland, saves settings, stashes the tray
    /// icon into `WindowLifecycle`, and exits `run_app_on_demand` so `eframe`
    /// drops its `Window` and sends `xdg_toplevel.destroy()` to the compositor.
    ///
    /// On a Mac with the menu bar item showing, the app leaves the Dock
    /// too, as a menu bar app does: a running dot under a window that is
    /// not there reads as open, and quitting it from the Dock would stop
    /// what the menu bar item keeps going. With no menu bar item the Dock
    /// icon stays, the one way back to the window.
    pub fn hide(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        // A screen nobody can see is not kept streaming: hidden, its
        // session ends, on every system (Wayland's hiding closes them all
        // anyway). Terminals and transfers go on where the window stays.
        self.leave_full_screen();
        while let Some(index) = self
            .work
            .tabs
            .iter()
            .position(|t| t.kind() == crate::workspace::Kind::Screen)
        {
            self.close_tab(index, false);
        }
        if crate::input::WindowLifecycle::is_wayland() {
            self.save_settings();
            self.env.lifecycle.stash_tray(self.tray.take());
            self.env.lifecycle.request_hide();
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if cfg!(target_os = "macos") && self.tray.is_some() {
            pace_sign::opened::dock(false);
            OUT_OF_DOCK.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn show_window(&mut self) {
        self.hidden = false;
        if OUT_OF_DOCK.swap(false, std::sync::atomic::Ordering::Relaxed) {
            pace_sign::opened::dock(true);
        }
        let ctx = self.env.ctx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.refresh_soon(&[RefreshKind::Probe]);
    }

    /// What closing the window would end: the computers whose screens (and,
    /// when it quits or on Wayland, terminals and files) are open in tabs,
    /// by their names, and how many file transfers would stop.
    pub fn closing_ends(&self, quit: bool) -> (Vec<String>, usize) {
        let all = quit || crate::input::WindowLifecycle::is_wayland();
        let mut computers: Vec<String> = Vec::new();
        for tab in &self.work.tabs {
            let ends = match tab.screen() {
                Some(screen) => !screen.over(),
                None => all,
            };
            let name = self.shown_of(tab.member().trim_end_matches(" (Guest)"));
            if ends && !computers.contains(&name) {
                computers.push(name);
            }
        }
        let transfers = if all {
            self.work.transfers.running()
        } else {
            0
        };
        (computers, transfers)
    }

    /// Quits: the window closes and the app with it.
    pub fn quit(&mut self) {
        self.quitting = true;
        self.env.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// A link the app was opened with: a pairing invite (`paceremote://pair/…`)
    /// starts joining a fleet, and a guest invite (its page's
    /// `https://remote.greg.tech/guest#…`, or `paceremote://guest/…` as the
    /// page opens the app with it) starts Join as a Guest. Anything else is
    /// not the app's to open, and says so.
    pub fn open_link(&mut self, link: &str) {
        if let Some(code) = pace_client::pair_link_in(link.to_owned()) {
            let name = pace_client::suggest_member_name(pace_cli::hostname());
            self.start_flow(pace_client::FlowKind::JoinInvite { name, code });
            return;
        }
        match pace_client::guest_link_in(link.to_owned()) {
            Some(link) => self.start_flow(pace_client::FlowKind::JoinAsGuest { link }),
            None => self.fail(crate::ops::Problem::new(
                "That link opens nothing here",
                "Pace Remote opens join codes and guest invites. Copy the whole link and try \
                 again.",
            )),
        }
    }

    fn tray_choice(&mut self, choice: crate::tray::Choice) {
        use crate::tray::Choice;
        match choice {
            Choice::Show => self.show_window(),
            Choice::AddDevice => {
                self.show_window();
                self.start_flow(pace_client::FlowKind::Add);
            }
            Choice::InviteGuest(computer) => {
                self.show_window();
                self.start_flow(pace_client::FlowKind::InviteGuest { computer });
            }
            #[cfg(target_os = "linux")]
            Choice::SetSharing(target_on) => {
                self.run_sharing_change(Some(target_on));
            }
            Choice::ToggleSharing => {
                self.run_sharing_change(None);
            }
            Choice::OpenSettings => {
                self.show_window();
                self.go(Page::Settings);
            }
            Choice::Link(link) => {
                self.show_window();
                self.open_link(&link);
            }
            Choice::Quit => self.quit(),
            Choice::End(id) => {
                if let Some(tray) = &self.tray {
                    tray.end(id);
                }
            }
            Choice::Open(name) => {
                if self.snap.is_none() {
                    self.pending_open = Some(name);
                    self.show_window();
                    return;
                }
                self.open_from_tray(name, false);
            }
        }
    }

    fn run_sharing_change(&mut self, explicit: Option<bool>) {
        use std::sync::atomic::Ordering;
        if self.toggling_share.swap(true, Ordering::SeqCst) {
            return;
        }
        struct ClearFlag(std::sync::Arc<std::sync::atomic::AtomicBool>);
        impl Drop for ClearFlag {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let guard = ClearFlag(self.toggling_share.clone());
        let facts = self.desk.host.facts();
        let host = self.desk.host.clone();
        let env = self.env.clone();
        let rt = self.rt.handle().clone();
        self.rt.spawn_blocking(move || {
            let _guard = guard;
            let target_on = match explicit {
                Some(on) => on,
                None => {
                    let running = if let Some(demo) = facts.demo {
                        demo
                    } else {
                        rt.block_on(ops::is_host_running(&env))
                            .unwrap_or_else(|| facts.running.is_some())
                    };
                    !running
                }
            };
            let change = if target_on {
                pace_client::native::HostChange::Start
            } else {
                pace_client::native::HostChange::Stop
            };
            let is_demo = facts.demo.is_some();
            match host.change(change) {
                Ok(_) => {
                    // Asynchronous service managers (systemd Type=simple, launchd,
                    // schtasks) may return slightly before `pace-host` writes or
                    // clears its running marker; wait briefly so the tray flips
                    // immediately instead of waiting for the next background poll.
                    if !is_demo {
                        for _ in 0..6 {
                            if rt.block_on(ops::is_host_running(&env)) == Some(target_on) {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(250));
                        }
                    }
                    host.check_again();
                    env.send(ops::Event::Note {
                        title: if target_on {
                            "Sharing Started".to_owned()
                        } else {
                            "Sharing Stopped".to_owned()
                        },
                        detail: if target_on {
                            "Your devices can open this computer now.".to_owned()
                        } else {
                            "This computer is no longer shared with your fleet.".to_owned()
                        },
                        tone: if target_on {
                            ops::Tone::Live
                        } else {
                            ops::Tone::Good
                        },
                    });
                }
                Err(failed) => {
                    let detail = match failed {
                        pace_client::native::HostFailed::NotApproved => {
                            "Administrator approval was canceled.".to_owned()
                        }
                        pace_client::native::HostFailed::NoPrompt { why, .. }
                        | pace_client::native::HostFailed::NoProgram(why)
                        | pace_client::native::HostFailed::Said(why) => ops::sentence(&why),
                    };
                    env.send(ops::Event::Note {
                        title: if target_on {
                            "Couldn't start sharing".to_owned()
                        } else {
                            "Couldn't stop sharing".to_owned()
                        },
                        detail,
                        tone: ops::Tone::Bad,
                    });
                }
            }
            // Refresh HostSettings directly regardless of active page or hidden
            // state so the tray menu and cached `facts.running` update at once.
            rt.block_on(ops::host_settings(env));
        });
    }

    fn try_pending_open(&mut self, probed: bool) {
        let Some(name) = self.pending_open.clone() else {
            return;
        };
        if self.open_from_tray(name, probed) {
            self.pending_open = None;
        }
    }

    /// Opens, focuses, or wakes `name` from a tray click. Returns `true` once
    /// handled (or no longer valid), or `false` if waiting for the first probe.
    fn open_from_tray(&mut self, name: String, probed: bool) -> bool {
        let Some(row) = self.rows().into_iter().find(|r| r.member.name == name) else {
            return probed;
        };
        if row.status.in_session() {
            self.show_window();
            self.focus_session(&name);
            true
        } else if row.status.answers() {
            self.show_window();
            self.open(&row.member);
            true
        } else if row.can_wake() {
            self.start_quiet(pace_client::FlowKind::Wake { computer: name });
            true
        } else if !probed && self.probes.is_empty() {
            self.pending_open = Some(name);
            false
        } else {
            self.show_window();
            true
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        let p = theme::palette(ui.ctx());
        ui.spacing_mut().item_spacing.y = space::S0_5;
        // The logo: the wordmark, whose p is the mark. The name is never
        // set in a font beside the mark.
        // Its first row is the title bar's: it moves the window, and on a
        // Mac holds the traffic lights before the wordmark.
        let row = titlebar::height(ui.ctx());
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), row), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Pace Remote"));
        let whole_row = rect.expand2(vec2(space::S3, 0.0));
        if titlebar::drag_zone(ui, whole_row, "sidebar", &self.taps) {
            self.work.focus_next = self.work.open;
        }
        let lights =
            titlebar::frame(ui.ctx()) == titlebar::Frame::Lights && !ctx_fullscreen(ui.ctx());
        // Letters 12 tall (10 beside the traffic lights): above the kit's
        // smallest, 8.
        let (left, letters) = if lights {
            (
                whole_row.left() + titlebar::LIGHTS_END,
                space::S3 - space::S0_5,
            )
        } else {
            // In line with the rows' icons' strokes below it.
            (rect.left() + space::S3 + space::S0_5, space::S3)
        };
        let rail = sidebar_width(ui.ctx()).0;
        if rail && !lights {
            // The rail keeps the mark: the wordmark's p, over the icons.
            let icon_x = rect.left() + space::S3 + size::ICON / 2.0;
            widgets::paint_mark(ui, pos2(icon_x, rect.center().y), letters, p.text);
        } else if !rail {
            widgets::paint_wordmark(ui, pos2(left, rect.center().y), letters, p.text);
        }
        ui.add_space(space::S2);
        for page in Page::ALL {
            // While a tab is in front no page is the one shown.
            let shown = self.page == page && !self.work.open;
            if widgets::sidebar_row(ui, page.icon(), page.name(), shown).clicked() {
                self.go(page);
            }
        }

        // The foot: Tailscale's state. Without Tailscale the fleet works on
        // the local network, which is not a failure.
        let (lamp, word) = match &self.tailnet {
            None => (widgets::Lamp::Idle, "Checking Tailscale".to_owned()),
            Some(Ok(_)) => (widgets::Lamp::Live, "Tailscale On".to_owned()),
            Some(Err(why)) if why.contains("not installed") => {
                (widgets::Lamp::Idle, "Local Network".to_owned())
            }
            Some(Err(_)) => (widgets::Lamp::Attention, "Tailscale Off".to_owned()),
        };
        let area = ui.max_rect();
        let row_h = theme::density(ui.ctx()).row.max(size::ICON_BUTTON);
        // The nav rows' two columns: the icon's center, and the label's left.
        // In the rail, its middle, as the rows' icons (a Mac's rail is wider).
        let icon_x = if rail {
            area.center().x
        } else {
            area.left() + space::S3 + size::ICON / 2.0
        };
        let label_x = icon_x + size::ICON / 2.0 + space::S3;
        let cy = area.bottom() - row_h / 2.0;
        // The foot opens Tailscale's own screen, where its state is said
        // and changed: the way a person reaches for it.
        let row = egui::Rect::from_min_max(
            pos2(area.left(), cy - row_h / 2.0),
            pos2(area.right(), cy + row_h / 2.0),
        );
        let r = ui
            .interact(row, egui::Id::unique("sidebar-tailscale"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &word));
        if r.hovered() || r.has_focus() {
            ui.painter().rect_filled(
                row,
                egui::CornerRadius::same(theme::radius::CONTROL as u8),
                p.row_hover,
            );
        }
        widgets::focus_ring(ui, &r, row, theme::radius::CONTROL);
        widgets::paint_lamp(
            ui.painter(),
            pos2(icon_x, cy),
            widgets::lamp_color(&p, lamp),
        );
        if r.clicked() {
            self.start_flow(pace_client::FlowKind::Tailscale);
        }
        if rail {
            // Its word on hover, where the rail has no room for it.
            widgets::tooltip_right(ui, &r, &word);
            return;
        }
        widgets::tooltip(ui, &r, "Tailscale…", &[]);
        let g = widgets::galley(ui, &word, Type::Status, p.text);
        ui.painter()
            .galley(pos2(label_x, cy - g.size().y / 2.0), g, p.text);
    }

    /// What failed, at the top of the page, until dismissed.
    fn problem_banner(&mut self, ui: &mut Ui) {
        let Some(problem) = self.problem.clone() else {
            return;
        };
        if widgets::banner(
            ui,
            widgets::Tone::Failed,
            &problem.title,
            &problem.detail,
            None,
            true,
        )
        .dismissed
        {
            self.problem = None;
        }
        ui.add_space(space::S4);
    }

    fn show_notices(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut hovered = false;
        if self.notices.is_empty() {
            return;
        }
        // A notice sits at the window's corner, where an open dialog keeps
        // its main button. It waits for the dialog, and then has its whole
        // time; one put away or withdrawn meanwhile is simply gone.
        if self.dialog.is_some() || self.question.is_some() {
            self.notices.retain(|n| !n.gone);
            for n in &mut self.notices {
                if let Some(lasts) = n.lasts {
                    n.until = n.until.max(now + lasts);
                }
            }
            return;
        }
        // Newest at the foot of the window's bottom right corner, the
        // others above it (brand/README.md, "Notice and Banner"). Each
        // arrives from the foot as the others slide up to make room, and
        // fades where it is when its time is up; then those above it close
        // up. It floats: nothing under it moves.
        let leave =
            // `Enter` away from on is the Leave fade (`pace_viewer::motion`).
            Duration::from_secs_f32(pace_viewer::motion::seconds(theme::Motion::Enter, false));
        let window = ctx.content_rect();
        let x = window.right() - space::S6;
        let foot = window.bottom() - space::S6;
        let mut above = 0.0;
        let mut acted = None;
        let mut put_away = None;
        for n in self.notices.iter().rev() {
            let id = egui::Id::unique(("notice", n.id));
            let leaving = now >= n.until;
            let (fade, rise) = if leaving {
                let t = (now - n.until).as_secs_f32() / leave.as_secs_f32().max(0.001);
                (1.0 - pace_brand::motion::ease(t), 0.0)
            } else {
                let t = theme::appear(ctx, id.with("in"), theme::Motion::Enter);
                (t, (1.0 - t) * widgets::kit_rise())
            };
            let offset = theme::glide(ctx, id.with("offset"), above);
            let shown = egui::Area::new(id)
                .order(egui::Order::Foreground)
                .fade_in(false)
                .interactable(!leaving)
                .pivot(egui::Align2::RIGHT_BOTTOM)
                .fixed_pos(egui::pos2(x, foot - offset + rise))
                .show(ctx, |ui| {
                    ui.set_opacity(fade);
                    ui.set_max_width(pace_brand::notice::WIDTH);
                    let tone = match n.tone {
                        Tone::Live => widgets::Tone::Live,
                        Tone::Good => widgets::Tone::Done,
                        Tone::Warn => widgets::Tone::Attention,
                        Tone::Bad => widgets::Tone::Failed,
                        Tone::Working => widgets::Tone::Working,
                    };
                    let (r, pressed) = widgets::notice(
                        ui,
                        tone,
                        &n.title,
                        &n.detail,
                        n.action.as_ref().map(|(label, _)| label.as_str()),
                    );
                    if pressed.action {
                        acted = Some(n.id);
                    }
                    // A click on it, its button aside, or on its close
                    // mark puts it away.
                    let clicked = r
                        .clone()
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked();
                    if (clicked || pressed.close) && !pressed.action {
                        put_away = Some(n.id);
                    }
                    r
                });
            hovered |= !leaving && shown.inner.contains_pointer();
            above += shown.response.rect.height() + pace_brand::notice::STACK_GAP;
            if leaving {
                ctx.request_repaint();
            }
        }
        if let Some(id) = put_away
            && let Some(n) = self.notices.iter_mut().find(|n| n.id == id)
        {
            n.until = now;
            n.gone = true;
        }
        // Its action: the notice goes, and what it named opens.
        if let Some(id) = acted
            && let Some(at) = self.notices.iter().position(|n| n.id == id)
        {
            let notice = self.notices.remove(at);
            match notice.action {
                Some((_, NoticeAction::Flow(kind))) => self.start_flow(kind),
                Some((_, NoticeAction::OpenAgain(member))) => {
                    let found = self
                        .snap
                        .as_ref()
                        .and_then(|s| s.members.iter().find(|m| m.name == member).cloned());
                    if let Some(member) = found {
                        self.open(&member);
                    }
                }
                None => {}
            }
        }
        // A notice stays while the pointer is on it, and has the shared
        // moment after it leaves (`pace_client::kit::notice_release_ms`).
        if hovered {
            let release = Duration::from_millis(pace_client::kit::notice_release_ms().into());
            for n in self.notices.iter_mut().filter(|n| n.until > now && !n.gone) {
                n.until = n.until.max(now + release);
            }
        }
        // One whose time is up is asked back for its fade.
        if let Some(next) = self
            .notices
            .iter()
            .map(|n| n.until)
            .filter(|u| *u > now)
            .min()
        {
            ctx.request_repaint_after(next - now);
        }
        self.notices.retain(|n| now < n.until + leave);
    }
}

/// Below this window width the sidebar is a rail of its pages' icons,
/// so the page keeps room for its cards.
const RAIL_BELOW: f32 = 900.0;

/// Whether the sidebar is the narrow rail, and how wide it is. With a
/// screen in front it is the rail at any width: the picture takes the
/// room, and the pages are an icon away.
pub fn sidebar_width(ctx: &egui::Context) -> (bool, f32) {
    let screen = ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::unique("screen-in-front"))
            .unwrap_or(false)
    });
    if ctx.content_rect().width() >= RAIL_BELOW && !screen {
        return (false, size::SIDEBAR);
    }
    // Past a Mac's traffic lights, which sit in its first row.
    let lights = titlebar::frame(ctx) == titlebar::Frame::Lights;
    let rail = space::S3 * 2.0 + size::ICON + space::S3 * 2.0;
    (
        true,
        if lights {
            rail.max(titlebar::LIGHTS_END + space::S2)
        } else {
            rail
        },
    )
}

/// `8585 …ae05` for a long ID: its first and last four.
pub fn short_id(id: &str) -> String {
    if id.len() > 10 {
        format!("{}…{}", &id[..4], &id[id.len() - 4..])
    } else {
        id.to_owned()
    }
}

/// The middle of the app's window as the viewer's SDL counts the desktop:
/// physical pixels on X11 and Windows, points on a Mac. `None` where the
/// window system does not say where windows are (Wayland).
fn window_middle(ctx: &egui::Context) -> Option<(i32, i32)> {
    let (rect, native) = ctx.input(|i| {
        let v = i.viewport();
        (v.outer_rect, v.native_pixels_per_point)
    });
    let middle = rect?.center();
    // egui's points are physical pixels over the app's own zoom.
    let to_desktop = if cfg!(target_os = "macos") {
        ctx.pixels_per_point() / native.unwrap_or(1.0).max(0.1)
    } else {
        ctx.pixels_per_point()
    };
    Some((
        (middle.x * to_desktop).round() as i32,
        (middle.y * to_desktop).round() as i32,
    ))
}

fn ctx_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}
