//! The system service on a Mac (docs/macos.md, "The System Service").
//!
//! macOS gives the same three jobs to three kinds of launchd job:
//!
//! - **A launch daemon**, started with the Mac, before anyone logs in: the
//!   service itself (`pace-host run --system`). It holds the device key
//!   and the roster, listens and runs the session. A daemon has no screen:
//!   it reads none and types on none.
//! - **A launch agent in the login window's session**
//!   (`LimitLoadToSessionType` `LoginWindow`, `pace-host helper
//!   --login-window`), which macOS starts as root whenever the login
//!   window is on the screen and ends when someone logs in. It reads that
//!   screen and types on it, for the daemon and for no one else.
//! - **A launch agent in each person's own session** (`Aqua`, `pace-host
//!   helper`), which stays only for the account the service was installed
//!   for: the owner's helper, as on Linux, and on a Mac also the reader of
//!   the owner's own screen, which only a program in that session can be.
//!
//! The login window and lock screen parts have not been run. It is built to
//! the pattern macOS documents for programs that must be at the login
//! window, and written so that a Mac where it does not work behaves as
//! before: the service is off until an administrator turns it on, and
//! turning it off gives the key back. docs/verification.md says what has
//! run and what to try on a Mac that can be logged out.

use super::{
    Places, Service,
    install::Account,
    policy::Console,
    remote::{RemoteCapture, RemoteInput, Target},
};
use crate::platform::{
    DesktopArea, Grab, InputInjector, Monitors, Piece, PointerWatcher, Rect, Screen, ScreenCapture,
    Shown,
};
use anyhow::{Context, bail};
use pace_protocol::{control::Control, input::InputEvent};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Once,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const DAEMON: &str = "com.paceremote.host";
const LOGIN_AGENT: &str = "com.paceremote.loginwindow";
const HELPER_AGENT: &str = "com.paceremote.helper";

/// Where the programs the service runs are kept: root's alone. An app in
/// /Applications belongs to whoever dragged it there, and a service
/// started from it would be that account's to replace.
fn bin_dir() -> PathBuf {
    PathBuf::from("/Library/Application Support/Pace Remote/bin")
}

fn daemon_plist() -> PathBuf {
    PathBuf::from(format!("/Library/LaunchDaemons/{DAEMON}.plist"))
}

fn agent_plist(label: &str) -> PathBuf {
    PathBuf::from(format!("/Library/LaunchAgents/{label}.plist"))
}

fn log_dir() -> PathBuf {
    PathBuf::from("/Library/Logs/Pace Remote")
}

/// The login window's helper's socket: root's alone.
pub fn login_window_socket(places: &Places) -> PathBuf {
    places
        .owner_dir()
        .with_file_name("pace-remote-login/helper.sock")
}

/// Who has the Mac's own screen.
#[derive(Clone, Copy)]
enum Holder {
    /// The system could not be asked.
    Unknown,
    /// Nobody's session: the login window.
    LoginWindow,
    /// That account's session, locked or not.
    Account(u32),
}

impl Holder {
    const UNKNOWN: u64 = u64::MAX;
    const LOGIN_WINDOW: u64 = u64::MAX - 1;
    const NOT_ASKED: u64 = u64::MAX - 2;

    fn ask() -> u64 {
        match crate::macos::console_user() {
            Ok(Some(uid)) => u64::from(uid),
            Ok(None) => Self::LOGIN_WINDOW,
            Err(_) => Self::UNKNOWN,
        }
    }

    /// As the system said within the last quarter of a second. Asking is a
    /// call to another process and the capture and input paths look at
    /// every frame and key, so a thread of its own asks and they read.
    fn now() -> Self {
        static SEEN: AtomicU64 = AtomicU64::new(Holder::NOT_ASKED);
        static ASKING: Once = Once::new();
        ASKING.call_once(|| {
            let _ = std::thread::Builder::new()
                .name("console-user".into())
                .spawn(|| {
                    loop {
                        SEEN.store(Self::ask(), Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(250));
                    }
                });
        });
        let seen = match SEEN.load(Ordering::Relaxed) {
            Self::NOT_ASKED => Self::ask(),
            seen => seen,
        };
        match seen {
            Self::UNKNOWN => Self::Unknown,
            Self::LOGIN_WINDOW => Self::LoginWindow,
            uid => Self::Account(uid as u32),
        }
    }
}

/// Whether the owner's session says its screen is locked, as their helper
/// last reported: 0 not known, 1 unlocked, 2 locked.
static LOCKED: AtomicU8 = AtomicU8::new(0);

/// Notes what the owner's helper said about the lock.
pub fn note_locked(locked: bool) {
    LOCKED.store(if locked { 2 } else { 1 }, Ordering::Relaxed);
}

/// What the Mac's own screen is showing, for the account the service was
/// installed for, put together by the same rule as on Linux
/// ([`Console::of`]). Another account's session is never shown.
pub fn showing(owner: u32) -> Console {
    use super::policy::{Class, Session};
    let session = match Holder::now() {
        Holder::Unknown => return Console::of(false, None, owner),
        Holder::LoginWindow => None,
        Holder::Account(uid) => Some(Session {
            uid,
            class: Class::User,
            // Locked, or not said yet: the more careful of the two.
            locked: LOCKED.load(Ordering::Relaxed) != 1,
        }),
    };
    Console::of(true, session, owner)
}

/// Which helper has the screen `console` names, if a viewer may be shown
/// it.
fn target_for(service: &Service, console: Console) -> anyhow::Result<Target> {
    console.for_viewer().map_err(super::console_failure)?;
    Ok(match console {
        Console::SignIn => Target {
            socket: login_window_socket(&service.places),
            peer: 0,
        },
        _ => Target::owner()?,
    })
}

/// The Mac's own displays as a picture of what it shows now would name
/// them, asked of the helper that has that screen, without opening one.
pub fn list_monitors() -> anyhow::Result<Vec<crate::platform::Monitor>> {
    let service = super::service().context("this process is not the system service")?;
    let target = target_for(service, showing(service.marker.owner_uid))?;
    super::remote::list_monitors(&target)
}

/// Whether `dir` is already what a helper may listen in: a real folder
/// of `uid`'s, closed to everyone else.
fn is_helper_folder(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o777 == 0o700)
}

/// Makes `dir` a folder for `uid`'s helper, unless it already is one: the
/// helpers outlive a restart of the daemon, and removing their folder
/// would leave them listening at a socket nobody can reach until the next
/// logout. Anything else at that name goes.
fn helper_folder(dir: &Path, uid: u32) {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, chown};
    if is_helper_folder(dir, uid) {
        return;
    }
    // A link is removed itself, never what it leads to.
    if std::fs::remove_dir_all(dir).is_err() {
        let _ = std::fs::remove_file(dir);
    }
    let made = std::fs::DirBuilder::new().mode(0o700).create(dir);
    let _ = chown(dir, Some(uid), None);
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    if let Err(e) = made {
        tracing::warn!("cannot make {}: {e}", dir.display());
    }
}

/// Makes the folders the helpers listen in, which macOS empties at every
/// start of the Mac: the owner's (theirs alone to listen in) and the login
/// window's (root's alone). Called by the daemon as it starts, and leaves
/// a folder that is already right as it is.
pub fn prepare(service: &Service) {
    helper_folder(&service.places.owner_dir(), service.marker.owner_uid);
    if let Some(dir) = login_window_socket(&service.places).parent() {
        helper_folder(dir, 0);
    }
    if let Some(dir) = service.places.status().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
}

/// Why what a viewer types and clicks can't reach `screen`, for the
/// viewer to say instead of letting keys vanish: loginwindow holds Secure
/// Event Input at the sign-in and lock screens, which drops every event a
/// program posts. A copy entitled to a virtual keyboard types there
/// through one (`crate::macos::hid_keyboard`); clicks have no such way
/// yet, and have not been run with it.
fn untypeable(screen: pace_protocol::control::HostScreen) -> Option<String> {
    use pace_protocol::control::HostScreen;
    if !matches!(screen, HostScreen::SignIn | HostScreen::Locked) {
        return None;
    }
    if crate::macos::hid_keyboard::entitled() {
        return None;
    }
    Some(
        "macOS keeps keys and clicks from every program at its sign-in and lock screens until          Apple grants Pace Remote the permission to type there, which a signed release will          carry. Someone at the Mac can sign in"
            .to_owned(),
    )
}

/// Why the screen a viewer is shown cannot be read, while a black picture
/// stands in for it (not while the Mac is locked, which is said on its
/// own), and a count of its changes, for the pointer watcher that tells
/// the viewer (`Control::Showing`).
static UNREADABLE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static UNREADABLE_CHANGES: AtomicU64 = AtomicU64::new(0);

fn note_unreadable(why: Option<String>) {
    let mut now = UNREADABLE.lock().unwrap_or_else(|e| e.into_inner());
    if *now != why {
        *now = why;
        UNREADABLE_CHANGES.fetch_add(1, Ordering::Relaxed);
    }
}

fn unreadable() -> Option<String> {
    UNREADABLE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// How often a screen that could not be read is tried again, with the
/// black picture kept as it is meanwhile: a helper that comes back, or a
/// permission given, shows within this long.
const READ_AGAIN: Duration = Duration::from_secs(3);

/// Why the owner's helper cannot read the screen, as far as macOS says:
/// it has not given the service's copy of `pace-host` the Screen
/// Recording permission. The login window's helper is root's, which
/// macOS does not ask.
pub fn unrecordable() -> Option<String> {
    if super::my_uid() == 0 || (!refused_for_test() && crate::macos::screen_recording_allowed()) {
        return None;
    }
    Some(format!(
        "Pace Remote's system service does not have macOS's Screen Recording permission. \
         At the Mac, turn on {} in System Settings, Privacy & Security, Screen & System \
         Audio Recording: the picture comes by itself once it is on",
        crate::macos::listed_as()
    ))
}

/// Whether to try reading a screen macOS says this program may not read:
/// once for each build, which is when macOS asks the owner. Each refused
/// try raises its dialog again, and the service tries every few seconds.
pub fn ask_once() -> bool {
    use crate::macos::grants::{self, Ask};
    if refused_for_test() {
        return false;
    }
    let Ok(root) = pace_network::standin::data_root() else {
        return false;
    };
    let dir = root.join("host");
    if grants::asked_before(&dir, Ask::Screen) {
        return false;
    }
    grants::note_asked(&dir, Ask::Screen);
    true
}

/// `PACE_TEST_NO_SCREEN_RECORDING`: the owner's helper takes the
/// permission as not given, and never tries, as on a Mac where it is off.
/// It only takes the screen away.
fn refused_for_test() -> bool {
    std::env::var_os("PACE_TEST_NO_SCREEN_RECORDING").is_some_and(|v| !v.is_empty())
}

/// An error from asking a helper for the screen, in words for the viewer.
fn words_of(e: &anyhow::Error) -> String {
    match e.downcast_ref::<super::Failure>() {
        Some(failure) => failure.0.clone(),
        None => format!("{e:#}"),
    }
}

/// The Mac's own screen for a person's viewer: read by whichever helper
/// has it (the login window's, or the owner's), and by another one when
/// the screen changes hands. While the owner's screen is locked macOS
/// lets no program in their session read it: the picture is then black,
/// the viewer is told the Mac is locked, and what is typed still reaches
/// the lock screen.
pub struct ConsoleCapture {
    service: &'static Service,
    console: Console,
    inner: Option<RemoteCapture>,
    /// The size last shown, kept while there is nothing to read.
    size: (u32, u32),
    black: Vec<u8>,
    /// The screen changed hands: the helper is asked again.
    moved: bool,
    /// A helper read the screen again, after a while with none: its size
    /// is the session's to take.
    opened: bool,
    tried: Instant,
    /// The viewer's own screen, told again to each helper that takes
    /// over the screen.
    viewer: Option<crate::platform::ViewerScreen>,
    /// How a made screen joins the desktop, told again likewise.
    join: (Option<pace_protocol::monitor::Join>, bool, bool),
    /// What the session chose to be shown and whether it wants the
    /// privacy screen, told again likewise: a helper that takes over
    /// starts on the main display, with nothing blanked.
    wanted: Option<Shown>,
    private: bool,
    /// Whether the session asked for the pointer in the picture, told
    /// again likewise.
    draws_pointer: bool,
    /// The most the picture is sent at, told again likewise: every
    /// display as one picture is fitted to it on the GPU.
    fit: Option<(u32, u32)>,
}

impl ConsoleCapture {
    fn open_inner(&mut self) -> anyhow::Result<()> {
        let target = target_for(self.service, self.console)?;
        let mut inner = RemoteCapture::open(&target)?;
        if let Some(viewer) = self.viewer {
            inner.set_viewer(viewer)?;
        }
        inner.set_join(self.join.0, self.join.1, self.join.2);
        if let Some(wanted) = &self.wanted {
            inner.show(wanted)?;
        }
        if self.private {
            inner.set_privacy(true);
        }
        if self.draws_pointer {
            inner.draw_pointer(true);
        }
        if let Some(limit) = self.fit {
            inner.fit_within(limit)?;
        }
        self.size = (inner.width(), inner.height());
        self.inner = Some(inner);
        Ok(())
    }

    /// Asks a helper for the screen, and notes why there is none: words
    /// for the viewer, except at the lock screen, which is told on its
    /// own.
    fn read_again(&mut self) -> bool {
        self.tried = Instant::now();
        self.inner = None;
        match self.open_inner() {
            Ok(()) => {
                note_unreadable(None);
                true
            }
            Err(e) => {
                tracing::debug!("the screen is not there to read: {e:#}");
                note_unreadable((self.console != Console::Locked).then(|| words_of(&e)));
                false
            }
        }
    }

    fn view_black(&mut self) -> Grab<'_> {
        let (w, h) = self.size;
        self.black.clear();
        self.black.resize(w as usize * h as usize * 4, 0);
        Grab {
            rect: Rect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            pixels: &self.black,
            stride: w as usize * 4,
        }
    }
}

impl ScreenCapture for ConsoleCapture {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        let service = super::service().context("this process is not the system service")?;
        let console = showing(service.marker.owner_uid);
        let mut capture = Self {
            service,
            console,
            inner: None,
            size: (1280, 800),
            black: Vec::new(),
            moved: false,
            opened: false,
            tried: Instant::now(),
            viewer: None,
            join: (None, false, false),
            wanted: None,
            private: false,
            draws_pointer: false,
            fit: None,
        };
        let opened = capture.open_inner();
        super::note_screen(match &opened {
            Ok(()) => Ok(capture.describe()),
            Err(e) => Err(format!("{e:#}")),
        });
        match opened {
            Ok(()) => {
                note_unreadable(None);
                Ok(capture)
            }
            // A locked Mac shows nothing to read, and is still opened: the
            // viewer types the password at it.
            Err(_) if console == Console::Locked => {
                note_unreadable(None);
                Ok(capture)
            }
            // Another account's screen, or one nobody can say whose.
            Err(e) if console.for_viewer().is_err() => Err(e),
            // A screen its helper cannot read yet (one not there yet, or
            // without macOS's permission) is opened black, with the reason
            // for the viewer, and read once it can be.
            Err(e) => {
                note_unreadable(Some(words_of(&e)));
                Ok(capture)
            }
        }
    }

    fn describe(&self) -> String {
        match &self.inner {
            Some(inner) => inner.describe(),
            None if self.console == Console::Locked => {
                "nothing: macOS shows a locked screen to no program".to_owned()
            }
            None => format!(
                "nothing yet, a black picture: {}",
                unreadable().unwrap_or_else(|| "the screen is not there to read".to_owned())
            ),
        }
    }

    fn width(&self) -> u32 {
        self.inner.as_ref().map_or(self.size.0, |c| c.width())
    }

    fn height(&self) -> u32 {
        self.inner.as_ref().map_or(self.size.1, |c| c.height())
    }

    fn area(&self) -> DesktopArea {
        match &self.inner {
            Some(inner) => inner.area(),
            None => DesktopArea {
                left: 0,
                top: 0,
                width: self.size.0,
                height: self.size.1,
            },
        }
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        let now = showing(self.service.marker.owner_uid);
        // Another account's desktop is shown to no one: the session ends
        // with the reason.
        now.for_viewer().map_err(super::console_failure)?;
        if now != self.console {
            self.console = now;
            self.moved = true;
            return Ok(true);
        }
        match &mut self.inner {
            Some(inner) => match inner.wait_for_change(deadline) {
                Ok(changed) => Ok(changed),
                // The helper went with its session (a login, a logout, a
                // lock): look again for who has the screen.
                Err(_) => {
                    self.inner = None;
                    self.moved = true;
                    Ok(true)
                }
            },
            None => {
                std::thread::sleep(
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(100)),
                );
                // Tried again now and then, the black picture kept as it
                // is meanwhile: the helper may be back, or the permission
                // given. Only a screen read is a change.
                if !self.moved && self.tried.elapsed() > READ_AGAIN && self.read_again() {
                    self.opened = true;
                }
                Ok(self.moved || self.opened)
            }
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        if self.inner.is_none() {
            return Ok(self.view_black());
        }
        self.inner.as_mut().expect("checked above").grab_all()
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        match &mut self.inner {
            Some(inner) => inner.grab_changed(),
            None => Ok(None),
        }
    }

    fn resized(&self) -> bool {
        self.moved || self.opened || self.inner.as_ref().is_some_and(|c| c.resized())
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        if self.moved || self.inner.is_none() {
            self.moved = false;
            self.opened = false;
            self.read_again();
            return Ok(());
        }
        if std::mem::take(&mut self.opened) {
            // Opened just now, at the size it has.
            return Ok(());
        }
        self.inner.as_mut().expect("checked above").resize()
    }

    fn monitors(&self) -> Monitors {
        match &self.inner {
            Some(inner) => inner.monitors(),
            None => Monitors {
                monitors: Vec::new(),
                shown: Shown::All,
                all: false,
                chosen_on_host: true,
                all_size: None,
                added: None,
                join: None,
                fitted: None,
                privacy: None,
                one_screen: None,
                withheld: None,
                only_screen: false,
            },
        }
    }

    fn pieces(&self) -> Vec<Piece> {
        match &self.inner {
            Some(inner) => inner.pieces(),
            None => vec![Piece::whole(self.area())],
        }
    }

    fn monitors_epoch(&self) -> u32 {
        self.inner.as_ref().map_or(0, |c| c.monitors_epoch())
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        self.wanted = Some(wanted.clone());
        match &mut self.inner {
            Some(inner) => inner.show(wanted),
            None => Ok(false),
        }
    }

    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        match &self.inner {
            Some(inner) => inner.sized_for(limit),
            None => (self.width(), self.height()),
        }
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        self.fit = Some(limit);
        match &mut self.inner {
            Some(inner) => inner.fit_within(limit),
            None => Ok(false),
        }
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        self.viewer = Some(viewer);
        match &mut self.inner {
            Some(inner) => inner.set_viewer(viewer),
            None => Ok(false),
        }
    }

    fn set_privacy(&mut self, on: bool) {
        self.private = on;
        if let Some(inner) = &mut self.inner {
            inner.set_privacy(on);
        }
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.draws_pointer = on;
        self.inner
            .as_mut()
            .is_some_and(|inner| inner.draw_pointer(on))
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        if let Some(inner) = &mut self.inner {
            inner.set_one_screen(want);
        }
    }

    fn someone_here(&mut self) -> bool {
        self.inner.as_mut().is_none_or(|c| c.someone_here())
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        self.join = (how.or(self.join.0), soft, private);
        if let Some(inner) = &mut self.inner {
            inner.set_join(how, soft, private);
        }
    }
}

impl Drop for ConsoleCapture {
    fn drop(&mut self) {
        note_unreadable(None);
    }
}

/// A viewer's mouse and keyboard on the Mac's own screen, through
/// whichever helper has it.
pub struct ConsoleInput {
    service: &'static Service,
    console: Console,
    area: DesktopArea,
    inner: Option<RemoteInput>,
}

impl ConsoleInput {
    fn inner(&mut self) -> Option<&mut RemoteInput> {
        let now = showing(self.service.marker.owner_uid);
        if now != self.console || self.inner.is_none() {
            self.console = now;
            self.inner = target_for(self.service, now)
                .and_then(|target| RemoteInput::open(&target, self.area))
                .ok();
        }
        self.inner.as_mut()
    }
}

impl InputInjector for ConsoleInput {
    fn for_screen(_: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        let service = super::service().context("this process is not the system service")?;
        Ok(Self {
            service,
            console: showing(service.marker.owner_uid),
            area,
            inner: None,
        })
    }

    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        match self.inner() {
            Some(inner) => inner.apply(event),
            // Nothing is typed on a screen the viewer is not shown.
            None => Ok(()),
        }
    }

    fn flush(&mut self) -> anyhow::Result<()> {
        if let Some(inner) = &mut self.inner
            && inner.flush().is_err()
        {
            // Its helper went with its session: the next event finds
            // whoever has the screen now.
            self.inner = None;
        }
        Ok(())
    }

    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        self.area = area;
        if let Some(inner) = &mut self.inner {
            inner.set_area(area, pieces);
        }
    }

    fn release_all(&mut self) {
        if let Some(inner) = &mut self.inner {
            inner.release_all();
        }
    }
}

/// The pointer's shape on the Mac's own screen, and with it the word on
/// which screen the viewer is looking at.
pub struct ConsolePointer {
    service: &'static Service,
}

impl PointerWatcher for ConsolePointer {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self {
            service: super::service().context("this process is not the system service")?,
        })
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        let owner = self.service.marker.owner_uid;
        // A screen that cannot be named, or is another account's, closes
        // the gate to guests (`picture::gate`); after any close the screen
        // is told again, which is the only way it opens.
        let mut told = None;
        let mut closes = crate::picture::gate::closes();
        // A screen that cannot be read is told too, with the reason.
        let mut unread_told = u64::MAX;
        while !stop.load(Ordering::Relaxed) {
            let seen = crate::picture::gate::closes();
            let unread_seen = UNREADABLE_CHANGES.load(Ordering::Relaxed);
            let console = showing(owner);
            let screen = console.for_viewer();
            if screen.is_err() {
                crate::picture::gate::close();
            }
            if let Ok(screen) = screen
                && (told != Some(screen) || seen != closes || unread_seen != unread_told)
            {
                (told, closes, unread_told) = (Some(screen), seen, unread_seen);
                // On a Mac the owner's helper runs only while the owner
                // is logged in: at the login window it is not there.
                let shells = super::remote::helper_connected();
                if !send(Control::Showing {
                    screen,
                    shells,
                    unreadable: unreadable(),
                    untypeable: untypeable(screen),
                }) {
                    return Ok(());
                }
            }
            let going = match target_for(self.service, console) {
                Ok(target) => super::remote::watch_pointer(
                    &target,
                    stop,
                    || {
                        showing(owner) == console
                            && UNREADABLE_CHANGES.load(Ordering::Relaxed) == unread_told
                    },
                    &mut send,
                )
                .unwrap_or(true),
                Err(_) => true,
            };
            if !going {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok(())
    }
}

/// `pace-host helper --login-window`: what macOS starts as root while
/// the login window is on the screen. It reads that screen and types on
/// it, for the daemon (root, as the kernel says of whoever connects) and
/// for no one else; each job is a process of its own, as for the owner's
/// helper. It ends, with every job, when macOS ends the login window's
/// session.
pub fn login_window(root: Option<&Path>) -> anyhow::Result<()> {
    use std::os::unix::net::UnixListener;
    anyhow::ensure!(
        super::my_uid() == 0,
        "the login window's helper is started by macOS, as root"
    );
    let places = match root {
        Some(root) => Places::under(root),
        None => Places::system(),
    };
    if places.read_marker().is_none() {
        return Ok(());
    }
    let path = login_window_socket(&places);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)
        .with_context(|| format!("cannot listen at {}", path.display()))?;
    for conn in listener.incoming() {
        let Ok(conn) = conn else {
            continue;
        };
        if !super::fdpass::peer_uid(&conn).is_ok_and(|uid| super::policy::is_peer(uid, 0)) {
            continue;
        }
        let _ = std::thread::Builder::new()
            .name("login-window-job".into())
            .spawn(move || {
                let _ = super::helper::serve_desk_only(conn);
            });
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Installing it.

fn launchctl(args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new("/bin/launchctl")
        .args(args)
        .output()
        .context("cannot run launchctl")?;
    if !out.status.success() {
        bail!(
            "launchctl {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether launchd has a job loaded at `target` (`system/label`).
fn is_loaded(target: &str) -> bool {
    launchctl(&["print", target]).is_ok()
}

/// Unloads a job and waits until launchd has let go of it: `bootout`
/// returns while a job is still ending, and a `bootstrap` then fails with
/// "5: Input/output error".
fn unload(target: &str) {
    if !is_loaded(target) {
        return;
    }
    let _ = launchctl(&["bootout", target]);
    let until = Instant::now() + Duration::from_secs(10);
    while is_loaded(target) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Loads the job at `plist` into `domain`, in place of the one loaded now.
/// A job that was loaded gets a few more tries, for launchd to finish with
/// the old one; a domain with nobody in it refuses at once.
fn reload(domain: &str, label: &str, plist: &Path) -> anyhow::Result<()> {
    let target = format!("{domain}/{label}");
    let was_loaded = is_loaded(&target);
    unload(&target);
    let plist = plist.to_string_lossy();
    let mut tries = if was_loaded { 20 } else { 1 };
    loop {
        tries -= 1;
        match launchctl(&["bootstrap", domain, &plist]) {
            Ok(_) => return Ok(()),
            Err(e) if tries == 0 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A launchd job that runs `pace-host` with `args`: kept running, and
/// loaded only into the kind of session named, when one is.
fn plist(label: &str, args: &[&str], session: Option<&str>, log: &str) -> String {
    let program = bin_dir().join("pace-host");
    let arguments: String = std::iter::once(program.to_string_lossy().into_owned())
        .chain(args.iter().map(|a| (*a).to_owned()))
        .map(|a| format!("        <string>{}</string>\n", xml(&a)))
        .collect();
    let session = session.map_or_else(String::new, |s| {
        format!("    <key>LimitLoadToSessionType</key>\n    <string>{s}</string>\n")
    });
    // launchd gives a job none of the environment of whoever installed it.
    let environment = pace_network::keystore::choice().map_or_else(String::new, |store| {
        format!(
            "    <key>EnvironmentVariables</key>\n    <dict>\n        <key>{}</key>\n        \
             <string>{store}</string>\n    </dict>\n",
            pace_network::keystore::VARIABLE
        )
    });
    let log = log_dir().join(log);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
{arguments}    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
{environment}{session}    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        log = xml(&log.to_string_lossy()),
    )
}

/// Writes a file that is root's alone to change.
fn root_file(path: &Path, text: &[u8], mode: u32) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let temp = path.with_extension("new");
    let _ = std::fs::remove_file(&temp);
    std::fs::write(&temp, text).with_context(|| format!("cannot write {}", temp.display()))?;
    std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temp, path).with_context(|| format!("cannot write {}", path.display()))
}

/// The service runs as root on a Mac: the login window's helper has to
/// be, and macOS has no account that packages make as Linux ones do.
pub fn service_account() -> anyhow::Result<(u32, u32)> {
    Ok((0, 0))
}

/// The program the service will run: this one, in the folder that is
/// root's alone, so that no account can change what runs as root
/// afterwards.
///
/// It has to be root's alone already where it is run from. A copy made
/// here from anywhere else would be a copy of whatever was at that path
/// when it was read, and a path in a folder some account can write (an
/// app dragged to Applications belongs to whoever dragged it, and so
/// does a build folder) is that account's to change between the
/// administrator starting this and the copy: that account would become
/// the root service. Linux has the same rule (`install.rs`), and there
/// the package puts the program in root's place. On a Mac the app's
/// switch makes the copy in the one step an administrator approves
/// (`pace-app`'s `mac_system_service`); by hand, the administrator makes
/// it, by name, and runs the install from it.
pub fn program(exe: &Path) -> anyhow::Result<PathBuf> {
    let to = bin_dir().join("pace-host");
    if let Err(why) = super::install::roots_alone(exe) {
        bail!(
            "the system service runs only a program that is root's alone, and this one is \
             not ({why}). Whoever can change the file an administrator installs from would \
             become the service, which runs as root. Put a copy where only root can write, \
             and install from the copy:\n  \
             sudo mkdir -p \"{dir}\"\n  \
             sudo install -m 755 \"{pace}\" \"{exe}\" \"{tailnet}\" \"{dir}/\"\n  \
             sudo \"{dir}/pace\" share on --system\n\
             The copy is what will run as root from then on: make it from a Pace Remote you \
             trust, as you would before running any installer",
            dir = bin_dir().display(),
            pace = exe.with_file_name("pace").display(),
            tailnet = exe.with_file_name(pace_network::node::PROGRAM).display(),
            exe = exe.display(),
        );
    }
    let same = match (std::fs::canonicalize(exe), std::fs::canonicalize(&to)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        // From another place that is root's alone: nobody but root could
        // have changed what is read here.
        use std::os::unix::fs::DirBuilderExt;
        let dir = bin_dir();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;
        let bytes = std::fs::read(exe).with_context(|| format!("cannot read {}", exe.display()))?;
        root_file(&to, &bytes, 0o755)?;
        // The built-in Tailscale, from the same place and on the same
        // terms: it runs as root beside the service.
        let node = exe.with_file_name(pace_network::node::PROGRAM);
        if super::install::roots_alone(&node).is_ok() {
            let bytes =
                std::fs::read(&node).with_context(|| format!("cannot read {}", node.display()))?;
            root_file(&dir.join(pace_network::node::PROGRAM), &bytes, 0o755)?;
        }
    }
    super::install::roots_alone(&to).map_err(|why| {
        anyhow::anyhow!("the service's program folder is not root's alone ({why})")
    })?;
    Ok(to)
}

/// Stops the host the owner runs as their own launch agent, which holds
/// the key and the port the service takes over. Done as the owner: root
/// changes nothing in their home folder.
pub fn stop_owner_host(owner: &Account) -> Option<String> {
    let command =
        super::install::as_account(owner, &["service", "uninstall", "--keep-shells"]).ok()?;
    super::install::owner_service_removed(owner, command)
}

pub fn running() -> bool {
    launchctl(&["print", &format!("system/{DAEMON}")]).is_ok()
}

/// The program the system service runs, which only root can change.
pub fn service_program() -> PathBuf {
    bin_dir().join("pace-host")
}

/// Starts the daemon and its helpers again on the programs in place, as
/// root. A helper that is not loaded (nobody is logged in, or the login
/// window is not showing) starts on the new program when it next is.
pub fn restart_jobs(owner_uid: u32) -> anyhow::Result<()> {
    launchctl(&["kickstart", "-k", &format!("system/{DAEMON}")])?;
    let _ = launchctl(&[
        "kickstart",
        "-k",
        &format!("gui/{owner_uid}/{HELPER_AGENT}"),
    ]);
    let _ = launchctl(&["kickstart", "-k", &format!("loginwindow/{LOGIN_AGENT}")]);
    Ok(())
}

pub fn turn_on(
    places: &Places,
    owner: &Account,
    _service_uid: u32,
    _service_gid: u32,
) -> anyhow::Result<Vec<String>> {
    std::fs::create_dir_all(log_dir())
        .with_context(|| format!("cannot create {}", log_dir().display()))?;
    // The service's host key is a file in this folder (`pace_network::keystore`
    // says why), and a backup is a copy of it that outlives the folder.
    let out_of_backups = Command::new("/usr/bin/tmutil")
        .arg("addexclusion")
        .arg(places.state())
        .output()
        .is_ok_and(|out| out.status.success());
    // The owner's helper runs as them, and launchd opens its log as them:
    // in root's folder it needs a file of its own, or launchd refuses to
    // start it at all (EX_CONFIG).
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, chown};
        let log = log_dir().join("helper.log");
        let _ = std::fs::remove_file(&log);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&log)
            .with_context(|| format!("cannot create {}", log.display()))?;
        chown(&log, Some(owner.uid), None)
            .with_context(|| format!("cannot hand {} to its owner", log.display()))?;
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600))?;
    }
    let jobs = [
        (
            daemon_plist(),
            DAEMON,
            vec!["run", "--system"],
            None,
            "host.log",
        ),
        (
            agent_plist(LOGIN_AGENT),
            LOGIN_AGENT,
            vec!["helper", "--login-window"],
            Some("LoginWindow"),
            "login-window.log",
        ),
        (
            agent_plist(HELPER_AGENT),
            HELPER_AGENT,
            vec!["helper"],
            Some("Aqua"),
            "helper.log",
        ),
    ];
    for (path, label, args, session, log) in &jobs {
        root_file(path, plist(label, args, *session, log).as_bytes(), 0o644)?;
    }
    reload("system", DAEMON, &daemon_plist())?;
    let mut said = vec![format!(
        "Installed the launch daemon {DAEMON} (the host, started with the Mac) and the launch \
         agent {LOGIN_AGENT} (reads the login window and types at it, as root, only while the \
         login window shows). Their program is a copy in {}, which only root can change.",
        bin_dir().display()
    )];
    if !out_of_backups {
        said.push(format!(
            "Could not exclude {} from Time Machine, and it holds this Mac's host key in a file: \
             exclude it in System Settings, or encrypt your backups.",
            places.state().display()
        ));
    }
    let gui = format!("gui/{}", owner.uid);
    said.push(
        match reload(&gui, HELPER_AGENT, &agent_plist(HELPER_AGENT)) {
            Ok(()) => format!(
                "Started {}'s helper ({HELPER_AGENT}): their shells, files, clipboard and \
                 sound, and their own screen.",
                owner.name
            ),
            Err(_) => format!(
                "{}'s helper ({HELPER_AGENT}) starts when they next log in.",
                owner.name
            ),
        },
    );
    said.push(
        "macOS asks once, in System Settings (Privacy & Security), to let this copy of \
         pace-host record the screen and control the computer: both are needed, and with \
         both it reads the login window too. Before the first login after a restart, a Mac \
         with FileVault shows Apple's own unlock screen, which no program runs behind: \
         someone types the disk password at the Mac (or it was restarted with `sudo fdesetup \
         authrestart`)."
            .to_owned(),
    );
    Ok(said)
}

/// Stops the daemon and its helpers, and changes nothing else: their
/// programs and plists stay until the key has gone back ([`remove`]).
pub fn stop(marker: Option<&super::Marker>) -> Vec<String> {
    unload(&format!("system/{DAEMON}"));
    if let Some(marker) = marker {
        unload(&format!("gui/{}/{HELPER_AGENT}", marker.owner_uid));
    }
    unload(&format!("loginwindow/{LOGIN_AGENT}"));
    vec![format!(
        "Stopped the launch daemon {DAEMON} and the launch agents {LOGIN_AGENT} and \
         {HELPER_AGENT}."
    )]
}

/// Undoes [`stop`], after a hand-back that failed. The login window's
/// agent comes back by itself when the login window next shows.
pub fn start_again(marker: Option<&super::Marker>) -> anyhow::Result<()> {
    reload("system", DAEMON, &daemon_plist())?;
    if let Some(marker) = marker {
        let gui = format!("gui/{}", marker.owner_uid);
        let _ = reload(&gui, HELPER_AGENT, &agent_plist(HELPER_AGENT));
    }
    Ok(())
}

/// Removes the jobs and the programs they ran. Last of all: the hand-back
/// runs from those programs.
pub fn remove(places: &Places, _marker: Option<&super::Marker>) -> Vec<String> {
    for path in [
        daemon_plist(),
        agent_plist(LOGIN_AGENT),
        agent_plist(HELPER_AGENT),
    ] {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(bin_dir());
    // What the service said of itself, a pairing it vouched for and its
    // Tailscale door go with it: otherwise its owner's programs would
    // still read where a service that is gone listened.
    if let Some(dir) = places.status().parent() {
        let _ = std::fs::remove_dir_all(dir);
    }
    vec![format!(
        "Removed the launch daemon {DAEMON}, the launch agents {LOGIN_AGENT} and \
         {HELPER_AGENT}, and the copy of the program they ran."
    )]
}

// ---------------------------------------------------------------------
// What `crate::platform` gives a session on a Mac: the local
// implementation in a person's own session, and in the system service the
// console's (for a person's viewer) or the owner's helper's (for the
// clipboard and sound).

use super::remote::{RemoteClipboard, RemoteSound};
use crate::macos::{
    audio::MacSound, capture::MacCapture, clipboard::MacClipboard, cursor::CursorWatcher,
    input::MacInput,
};
use crate::platform::{SoundCapture, SystemClipboard};

pub enum Capture {
    Local(Box<MacCapture>),
    Console(Box<ConsoleCapture>),
}

macro_rules! each {
    ($self:ident, $c:ident => $e:expr) => {
        match $self {
            Self::Local($c) => $e,
            Self::Console($c) => $e,
        }
    };
}

impl ScreenCapture for Capture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Console(Box::new(ConsoleCapture::for_screen(screen)?))
        } else {
            Self::Local(Box::new(MacCapture::for_screen(screen)?))
        })
    }
    fn describe(&self) -> String {
        each!(self, c => c.describe())
    }
    fn width(&self) -> u32 {
        each!(self, c => c.width())
    }
    fn height(&self) -> u32 {
        each!(self, c => c.height())
    }
    fn area(&self) -> DesktopArea {
        each!(self, c => c.area())
    }
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        each!(self, c => c.wait_for_change(deadline))
    }
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        each!(self, c => c.grab_all())
    }
    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        each!(self, c => c.grab_changed())
    }
    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        each!(self, c => c.pinnable_memory())
    }
    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        each!(self, c => c.sized_for(limit))
    }
    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        each!(self, c => c.fit_within(limit))
    }
    fn resized(&self) -> bool {
        each!(self, c => c.resized())
    }
    fn resize(&mut self) -> anyhow::Result<()> {
        each!(self, c => c.resize())
    }
    fn monitors(&self) -> Monitors {
        each!(self, c => c.monitors())
    }
    fn pieces(&self) -> Vec<Piece> {
        each!(self, c => c.pieces())
    }
    fn monitors_epoch(&self) -> u32 {
        each!(self, c => c.monitors_epoch())
    }
    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        each!(self, c => c.show(wanted))
    }
    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        each!(self, c => c.set_viewer(viewer))
    }
    fn set_privacy(&mut self, on: bool) {
        each!(self, c => c.set_privacy(on))
    }
    fn draw_pointer(&mut self, on: bool) -> bool {
        each!(self, c => c.draw_pointer(on))
    }
    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        each!(self, c => c.set_one_screen(want))
    }
    fn someone_here(&mut self) -> bool {
        each!(self, c => c.someone_here())
    }
    fn made_id(&self) -> Option<String> {
        each!(self, c => c.made_id())
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        each!(self, c => c.set_join(how, soft, private))
    }

    fn link(&mut self) -> crate::encode::Link {
        each!(self, c => c.link())
    }

    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        each!(self, c => c.set_direct(direct))
    }

    fn pace(&mut self, fps: u32) {
        each!(self, c => c.pace(fps))
    }
}

pub enum Input {
    Local(Box<MacInput>),
    Console(Box<ConsoleInput>),
}

impl InputInjector for Input {
    fn for_screen(screen: &Screen, area: DesktopArea) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Console(Box::new(ConsoleInput::for_screen(screen, area)?))
        } else {
            Self::Local(Box::new(MacInput::for_screen(screen, area)?))
        })
    }
    fn apply(&mut self, event: &InputEvent) -> anyhow::Result<()> {
        each!(self, i => i.apply(event))
    }
    fn flush(&mut self) -> anyhow::Result<()> {
        each!(self, i => i.flush())
    }
    fn set_area(&mut self, area: DesktopArea, pieces: Vec<Piece>) {
        each!(self, i => i.set_area(area, pieces))
    }
    fn release_all(&mut self) {
        each!(self, i => i.release_all())
    }
}

/// Where the keyboard's focus is: read here in a person's own session,
/// or by the owner's helper for the system service.
pub enum Focus {
    Local(crate::macos::focus::MacFocus),
    Remote(super::remote::RemoteFocus),
}

impl crate::platform::FocusWatcher for Focus {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Remote(super::remote::RemoteFocus::for_screen(screen)?)
        } else {
            Self::Local(crate::macos::focus::MacFocus::for_screen(screen)?)
        })
    }

    fn watch(
        self,
        stop: &AtomicBool,
        send: impl FnMut(crate::focus::Focused) -> bool,
    ) -> anyhow::Result<()> {
        match self {
            Self::Local(w) => w.watch(stop, send),
            Self::Remote(w) => w.watch(stop, send),
        }
    }
}

pub enum Pointer {
    Local(Box<CursorWatcher>),
    Console(ConsolePointer),
}

impl PointerWatcher for Pointer {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Console(ConsolePointer::for_screen(screen)?)
        } else {
            Self::Local(Box::new(CursorWatcher::for_screen(screen)?))
        })
    }
    fn watch(self, stop: &AtomicBool, send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        match self {
            Self::Local(w) => w.watch(stop, send),
            Self::Console(w) => w.watch(stop, send),
        }
    }
}

/// Where the pointer is: asked of macOS in a person's own session, and
/// for the system service, which reads the screen from outside it, by the
/// helper that watches the pointer on the screen in use.
pub enum Place {
    Local,
    Helper,
}

impl crate::platform::PointerPlace for Place {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Helper
        } else {
            Self::Local
        })
    }
    fn at(&mut self) -> Option<crate::platform::PointerAt> {
        match self {
            Self::Local => crate::macos::input::pointer_in_picture()
                .map(|(x, y)| crate::platform::PointerAt::Picture(x, y)),
            Self::Helper => crate::platform::told::read(),
        }
    }
}

pub enum Clipboard {
    Local(Box<MacClipboard>),
    Remote(RemoteClipboard),
}

impl SystemClipboard for Clipboard {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Remote(RemoteClipboard::for_screen(screen)?)
        } else {
            Self::Local(Box::new(MacClipboard::for_screen(screen)?))
        })
    }
}

impl pace_clipboard::Board for Clipboard {
    fn wait_for_change(&mut self, timeout: Duration) -> anyhow::Result<bool> {
        match self {
            Self::Local(c) => c.wait_for_change(timeout),
            Self::Remote(c) => c.wait_for_change(timeout),
        }
    }
    fn read(&mut self) -> anyhow::Result<pace_protocol::share::Clip> {
        match self {
            Self::Local(c) => c.read(),
            Self::Remote(c) => c.read(),
        }
    }
    fn set(&mut self, clip: pace_protocol::share::Clip) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.set(clip),
            Self::Remote(c) => c.set(clip),
        }
    }
    fn claim(&mut self, promised: std::sync::Arc<pace_clipboard::Promised>) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.claim(promised),
            Self::Remote(c) => c.claim(promised),
        }
    }
    fn holds(&self, promised: &std::sync::Arc<pace_clipboard::Promised>) -> bool {
        match self {
            Self::Local(c) => c.holds(promised),
            Self::Remote(c) => c.holds(promised),
        }
    }
    fn release(
        &mut self,
        promised: &std::sync::Arc<pace_clipboard::Promised>,
    ) -> anyhow::Result<()> {
        match self {
            Self::Local(c) => c.release(promised),
            Self::Remote(c) => c.release(promised),
        }
    }
}

pub enum Sound {
    Local(Box<MacSound>),
    Remote(RemoteSound),
}

impl SoundCapture for Sound {
    fn open(source: Option<&str>, frame_samples: usize) -> anyhow::Result<Self> {
        Ok(if super::in_service() {
            Self::Remote(RemoteSound::open(source, frame_samples)?)
        } else {
            Self::Local(Box::new(MacSound::open(source, frame_samples)?))
        })
    }
    fn describe(&self) -> String {
        match self {
            Self::Local(s) => s.describe(),
            Self::Remote(s) => s.describe(),
        }
    }
    fn read(&mut self, out: &mut [f32]) -> anyhow::Result<Option<Duration>> {
        match self {
            Self::Local(s) => s.read(out),
            Self::Remote(s) => s.read(out),
        }
    }
}
