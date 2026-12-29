//! The client side of a session, as a library: device identity, its fleet
//! (joining, the roster's hosts), saved hosts and their keys, the
//! connection and handshake with reconnecting, video reassembly with loss
//! recovery, input, sharing, monitors, sound and controllers. No window
//! and no decoder: the app decodes (VideoToolbox, MediaCodec, FFmpeg on a
//! desktop) and draws the picture itself.
//!
//! The phone and tablet apps reach it through bindings UniFFI generates;
//! the desktop app and its viewer call it from Rust ([`native`]).
//! Everything here is called from the app's threads and calls back on this
//! library's own threads: a listener hops to its UI thread itself.

// A panic in a call from Swift or Kotlin ends the app: UniFFI raises it
// there as an error the generated code does not catch. One on a session's
// thread ends the session. So nothing here unwraps or panics on purpose:
// what can fail says so (`ClientError`), and locks are taken as a panic
// left them (`pace_network::lock`).
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable,
        clippy::todo,
        clippy::unimplemented
    )
)]

#[cfg(target_os = "android")]
mod android;
mod bar;
mod coast;
mod deck;
mod ended;
mod fleet;
pub mod flow;
mod flows;
mod for_ai;
mod gamepad;
mod guest;
mod held_back;
mod here;
pub mod home;
mod hosts;
pub mod keeping_up;
pub mod kit;
mod labels;
pub mod last_seen;
mod manage;
mod microphone;
pub mod monitors;
pub mod nal;
pub mod native;
mod net;
mod open;
mod pacing;
pub mod permissions;
mod phone_video;
pub mod picture_state;
mod pictures;
mod pointer_choice;
mod preset;
mod quick;
mod reach;
mod reconnecting;
mod records;
mod remote_files;
mod role;
mod running;
mod said;
mod session;
mod share;
mod shell;
mod sound;
mod statistics;
pub mod status;
pub mod touch;
mod touch_pad;
mod trackpad;
mod typing;
mod update;
mod waking;
mod ways;

#[cfg(target_os = "android")]
pub use android::{AndroidKeystore, set_android_keystore};
pub use bar::{BarRow, BarShape, BarTool, PillPlace, bar_row, pill_place, session_bar};
pub use coast::{CoastFill, CoastShape, coast};
pub use deck::{DeckAction, DeckKey, DeckRect, LaptopDeck, laptop_deck};
pub use ended::{
    EndedPanel, QUIET_AFTER, ReconnectingBanner, SessionAct, SessionButton, command_line,
    connecting as connecting_state, quiet_banner, session_stopped,
};
pub use fleet::{
    FleetPanel, FleetPanels, FleetRemoval, FleetStatus, HostEntry, suggest_member_name,
};
pub use flow::{Block, Effect, Flow, FlowButton, FlowKind, FlowListener, Screen};
pub use flows::{
    FleetMenu, FleetNotice, FlowEntry, GroupMenu, LeaveAsk, MemberMenu,
    gallery::{GalleryPages, NoticeSample, gallery_notices, gallery_pages},
    words::{ADD_A_DEVICE, HOST_ONLY_HERE},
};
pub use for_ai::{ForAiWords, for_ai_words};
pub use gamepad::{
    ControllerCaps, ControllerFinger, ControllerKind, ControllerListener, ControllerMotion,
    ControllerState,
};
pub use guest::{
    GuestBlank, GuestFix, GuestSeat, ScanKind, VisitEnded, guest_chip, guest_link_in,
    guest_visit_ended, guest_visit_notice, invite_listening_words, invite_share_text, pair_link_in,
    scan_reads,
};
pub use here::{OtherDevice, guest_line, here_button_count, here_name, here_now_label};
pub use home::{
    CardAct, CardButton, ComputerCard, EmptyPage, FleetChip, FleetChoice, FleetFilter, FleetRow,
    FleetTable, GroupChip, HomeChoice, HomePage, OpenAll, PlaceWords, SidebarList, SidebarRow,
    SidebarSection, TailscaleRow, fleet_table, home_page, place_words, sidebar_list, tailscale_row,
};
pub use hosts::SavedHost;
pub use labels::{
    FilesWords, RunningWords, SessionWords, TerminalWords, bar_words, clash_words, delete_question,
    delete_row, files_words, folder_empty, kept_list, kept_title, running_words, session_words,
    terminal_words, transfers_summary,
};
pub use last_seen::{
    EmptyFleetWords, LastSeen, OfflineBanner, empty_fleet_words, last_seen_words, offline_banner,
};
pub use manage::{FleetMember, ManagedFleet, RootKeyStore, WayBack, parse_join_code};
pub use microphone::{MicrophoneState, MicrophoneStep, takes_microphone};
pub use nal::parameter_sets;
pub use native::{FrameSink, Native, Taken};
pub use open::{
    Fold, LaptopSplit, OpenItem, OpenKind, OpenSet, OpenView, OpenWords, Opened, PanelKind, Strip,
    StripTab, laptop_split, on_external_says, open_words, strip_label,
};
pub use pacing::{Pacer, PresentPacer, pacing_clock_ns};
pub use phone_video::{RecoveryProbe, recovery_probes};
pub use picture_state::{PictureCause, PictureState, state_cue_ms};
pub use pictures::{LastPicture, LastPicturesListener, PictureMoment, PixelOrder, TakenPicture};
pub use pointer_choice::{
    PointerChoice, PointerChoiceShown, PointerSetting, pointer_choice_key, pointer_choice_named,
    pointer_points_per_pixel, pointer_setting,
};
pub use preset::{
    GamesOffer, PicturePreset, PresetInfo, picture_default_says, picture_presets, preset_key,
    preset_named,
};
pub use quick::{QuickKind, QuickLink, QuickTarget, quick_link, quick_link_missing};
pub use reach::{HostCheck, NamedKind, Reach, named_kind, open_on_label};
pub use records::*;
pub use remote_files::{
    ClashChoice, FileKind, RemoteEntry, RemoteFiles, RemoteFolder, TransferClash, TransferInfo,
    TransferPhase, path_to_copy, size_words, transfers_notice,
};
pub use role::{FleetRole, RoleWords, role_words};
pub use running::UpcomingReady;
pub(crate) use running::*;
pub use said::{
    FilesHeld, Moment, SessionSwitch, SwitchWords, files_outcome_lines, files_progress_lines, says,
    switch_words,
};
pub use session::*;
pub use shell::{
    CellSpan, CursorKind, KeptShell, KeptShells, ScreenListener, SelectBy, TerminalGrid,
    TerminalLine, TerminalPhase, TerminalSession, TerminalStatus, TextRun,
};
pub use statistics::{Fact, PictureShown, Statistics, delay_words, quality_word};
pub use status::{
    DeviceKind, DeviceNow, DeviceStatus, FleetDevice, SessionNow, Shown, TailnetSays,
};
pub use touch_pad::{
    PadControl, PadControlKind, PadEdit, PadFold, PadLive, PadRoom, PillSpot, TouchGamepad,
};
pub use typing::{
    FollowStep, KeyboardFollow, KeyboardMove, RowAction, RowKey, Typed, Typing, TypingPreview,
    TypingStep, key_row, usage as us_key_for_char,
};

use pace_network::lock::Locked;
use pace_network::{Identity, ServerTrust};
use pace_protocol::{control::Codec, input::InputEvent, now_micros};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

uniffi::setup_scaffolding!();

/// One async runtime for every session the app opens.
#[allow(
    clippy::expect_used,
    reason = "without threads of its own this library can do nothing at all"
)]
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("pace-client")
            .enable_all()
            .build()
            .expect("the session runtime starts")
    })
}

/// Every panic in this library, on any thread, goes to the system's log
/// (the unified log on iOS, through syslog; logcat on Android) with its
/// thread and place. A session that ended "because of a bug in Pace
/// Remote" then says which, and one on a thread nobody waits for is seen.
#[cfg(any(target_os = "ios", target_os = "android"))]
fn log_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        pace_network::log::tell_panics(|line| {
            let Ok(line) = std::ffi::CString::new(line.replace('\0', " ")) else {
                return;
            };
            #[cfg(target_os = "ios")]
            // SAFETY: a format of one `%s`, and a C string that outlives the call.
            unsafe {
                libc::syslog(libc::LOG_ERR, c"pace-client: %s".as_ptr(), line.as_ptr());
            }
            #[cfg(target_os = "android")]
            {
                #[link(name = "log")]
                unsafe extern "C" {
                    fn __android_log_write(
                        priority: libc::c_int,
                        tag: *const libc::c_char,
                        text: *const libc::c_char,
                    ) -> libc::c_int;
                }
                const ERROR: libc::c_int = 6;
                // SAFETY: two C strings that outlive the call.
                unsafe {
                    __android_log_write(ERROR, c"pace-client".as_ptr(), line.as_ptr());
                }
            }
        });
    });
}

/// This device: its key, the hosts it knows, and the keys they showed.
#[derive(uniffi::Object)]
pub struct Device {
    dir: PathBuf,
    /// Replaced when the device leaves its fleet: it comes back with a
    /// new key.
    identity: Mutex<Arc<Identity>>,
    hosts: Mutex<()>,
    /// Where the app keeps the fleet's root key (the Keychain).
    root_store: Mutex<Option<Arc<dyn manage::RootKeyStore>>>,
    /// On a desktop: the places and the Tailscale the `pace` command
    /// uses, in place of a phone's own folder and resolver.
    desk: Option<Arc<dyn native::Desk>>,
    /// What the flows call this device in a sentence and in a title:
    /// "phone" and "Phone", "iPad", or "device" and "Device".
    called: Mutex<(String, String)>,
    /// Where it waits to join in place of its tailnet address: for the
    /// `probe` example on a stand-in machine, which has no tailnet.
    listen_at: Mutex<Option<std::net::SocketAddr>>,
    /// The offer of the fleet's key the person turned down here: where it
    /// was open, and the roster's version that made it.
    declined: Mutex<Option<(std::net::SocketAddr, u64)>>,
    /// Joining a fleet is under way: the fleet's files can be there while
    /// this device still keeps the fleet key (its person answering the
    /// system's prompt), and until the join ends this device is in no
    /// fleet yet ([`Joining`]).
    joining: std::sync::atomic::AtomicBool,
    /// What the app measured of its own permissions, and a count of
    /// changes ([`permissions`]).
    permissions: Mutex<(u64, Vec<permissions::Measured>)>,
    /// Who is knocking at the fleet's computers, as their checks said, and
    /// which computers' Invite a Guest is in front of the person
    /// ([`guest::Knocks`]).
    knocks: Mutex<guest::Knocks>,
}

/// While held, this device is joining a fleet: [`Device::fleet_status`]
/// says it is in none and [`Device::managed_fleet`] says nothing, so an app
/// that reloads meanwhile (the system's prompt to keep the fleet key comes
/// and goes) keeps the joining flow up, and never calls a key that is
/// still being kept gone. Let go when the join ends, however it ends.
pub(crate) struct Joining(Arc<Device>);

impl Joining {
    pub(crate) fn start(device: Arc<Device>) -> Self {
        device
            .joining
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Self(device)
    }
}

impl Drop for Joining {
    fn drop(&mut self) {
        self.0
            .joining
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Device {
    /// A join is under way ([`Joining`]).
    pub(crate) fn joining(&self) -> bool {
        self.joining.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Device {
    pub(crate) fn identity(&self) -> Arc<Identity> {
        self.identity.locked().clone()
    }

    /// Sets this device's key aside (`device-key-left-<time>`, still kept
    /// where it was) and makes a new one: a fleet never admits a key it
    /// removed again.
    pub(crate) fn new_identity(&self) -> Result<(), ClientError> {
        let path = self.dir.join("device-key.pem");
        let aside = self.dir.join(format!(
            "device-key-left-{}.pem",
            pace_protocol::now_micros() / 1_000_000
        ));
        pace_network::keystore::move_to(&path, &aside)
            .map_err(|e| failed(format!("Couldn't set this device's key aside: {e}")))?;
        let identity = Identity::load_or_create(&path)
            .map_err(|e| failed(format!("Couldn't make this device's new key: {e}")))?;
        *self.identity.locked() = Arc::new(identity);
        Ok(())
    }
    fn saved_path(&self) -> PathBuf {
        self.dir.join("hosts.json")
    }

    /// This device on a desktop ([`native::device`]).
    pub(crate) fn at_desk(desk: Arc<dyn native::Desk>) -> Result<Arc<Self>, ClientError> {
        let paths = desk.paths();
        let identity = paths
            .viewer()
            .map_err(|e| failed(format!("Couldn't open this device's key: {e:#}")))?;
        Ok(Self::answering(Arc::new(Self {
            dir: paths.beside_fleet(),
            identity: Mutex::new(Arc::new(identity)),
            hosts: Mutex::new(()),
            root_store: Mutex::new(None),
            desk: Some(desk),
            called: Mutex::new(("device".into(), "Device".into())),
            listen_at: Mutex::new(None),
            declined: Mutex::new(None),
            joining: Default::default(),
            permissions: Default::default(),
            knocks: Default::default(),
        })))
    }

    /// While the app runs, an admin device gives the fleet's roster to the
    /// devices it added that have no computer to ask (`pace_network::door`).
    fn answering(device: Arc<Self>) -> Arc<Self> {
        if !cfg!(test) {
            // Whatever changed the fleet while no app ran.
            let sweeping = device.clone();
            runtime().spawn_blocking(move || sweeping.pictures().sweep(&sweeping.own_keys()));
            let weak = Arc::downgrade(&device);
            pace_cli::keep_door(move || weak.upgrade().map(|device| device.paths()));
        }
        device
    }

    /// The keys this device has in a fleet: the one it opens computers
    /// with, and on a computer that shares its screen its host's too. Read
    /// from their public halves, so nothing is asked of a key store.
    pub(crate) fn own_keys(&self) -> Vec<pace_network::Fingerprint> {
        match &self.desk {
            Some(desk) => {
                let paths = desk.paths();
                Identity::fingerprint_at(&paths.viewer_key)
                    .into_iter()
                    .chain(paths.host_fingerprint().ok().flatten())
                    .collect()
            }
            None => vec![self.identity().fingerprint()],
        }
    }

    /// What to call this device in a sentence ("phone") and in a title
    /// ("Phone").
    pub(crate) fn called(&self) -> (String, String) {
        self.called.locked().clone()
    }
}

#[uniffi::export]
impl Device {
    /// Opens this device's data in `data_dir`, creating its key on first
    /// use: in the Secure Enclave, which signs with it and never gives it
    /// out (`pace_network::keystore`). A key kept as a file, where the
    /// Secure Enclave would not take it, is sealed the first time it does.
    #[uniffi::constructor]
    pub fn open(data_dir: String) -> Result<Arc<Self>, ClientError> {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        log_panics();
        let dir = PathBuf::from(data_dir);
        let identity = Identity::load_or_create(&dir.join("device-key.pem"))
            .map_err(|e| failed(format!("Couldn't open this device's key: {e}")))?;
        Ok(Self::answering(Arc::new(Self {
            dir,
            identity: Mutex::new(Arc::new(identity)),
            hosts: Mutex::new(()),
            root_store: Mutex::new(None),
            desk: None,
            called: Mutex::new(("device".into(), "Device".into())),
            listen_at: Mutex::new(None),
            declined: Mutex::new(None),
            joining: Default::default(),
            permissions: Default::default(),
            knocks: Default::default(),
        })))
    }

    /// For trying the app where callers cannot reach it at its tailnet
    /// address (a simulator behind its Mac's firewall, a stand-in machine
    /// with no tailnet): wait to join, and offer the fleet's key, at
    /// `address` (`127.0.0.1:50607`) instead. Only a debug build of the
    /// app and the `probe` example call it.
    pub fn stand_in_listen(&self, address: String) -> Result<(), ClientError> {
        let at = address
            .parse()
            .map_err(|_| failed(format!("{address} isn't an address and a port.")))?;
        *self.listen_at.locked() = Some(at);
        Ok(())
    }

    /// What the flows call this device: `word` in a sentence ("phone",
    /// "iPad", "tablet"), `title` in a title ("Phone", "iPad", "Tablet").
    /// "device" and "Device" until the app says.
    pub fn call_it(&self, word: String, title: String) {
        *self.called.locked() = (word, title);
    }

    /// Where this device's key is kept, as a sentence for the person:
    /// in the Secure Enclave, sealed by it, in the Keychain, or in a file
    /// with the reason no store took it (`pace_network::keystore`).
    pub fn key_storage(&self) -> String {
        let identity = self.identity();
        let kept = identity.kept();
        match &kept.why {
            Some(why) => {
                format!("This device's key is a file only this app can read, because {why}.")
            }
            None => format!("This device's key is kept {}.", kept.store.says()),
        }
    }

    /// The hosts this device has saved, as the host list shows them.
    pub fn hosts(&self) -> Vec<SavedHost> {
        let _lock = self.hosts.locked();
        hosts::read_saved(&self.saved_path())
    }

    /// Starts a session with the host at `address` (a tailnet name or
    /// address, with an optional port); `name` is what to call it in
    /// messages. Returns at once; what happens is reported to `listener`,
    /// starting with `Connecting`. A session that worked and then dropped
    /// reconnects by itself.
    pub fn connect(
        self: Arc<Self>,
        name: String,
        address: String,
        options: ConnectOptions,
        listener: Arc<dyn SessionListener>,
    ) -> Arc<Session> {
        self.opened_now(&name);
        let codecs = options.codecs.iter().map(|&c| c.into()).collect();
        let codecs_hw = options.hardware_codecs.iter().map(|&c| c.into()).collect();
        let codecs_444 = options.codecs_444.iter().map(|&c| c.into()).collect();
        let h264_recovery = options.h264_recovery;
        let sink = Box::new(nal::ForApp::new(listener.clone()));
        let screens = monitors::Screens::new(self.dir.join("screens.json"));
        start(
            self,
            Start {
                name,
                address,
                options,
                codecs,
                codecs_444,
                codecs_hw,
                // The apps decode with the platform's own decoder
                // (VideoToolbox on iOS), which shows a host's scaled HEVC.
                scaled_hevc: true,
                h264_recovery,
                // The system's own decoder shows every profile at once.
                h264_baseline: false,
                gamepads: true,
                // A phone's or tablet's keyboard follows the computer's
                // text fields.
                focus_hints: true,
                remembered: None,
                screens: Some(screens),
                show: None,
                privacy: None,
                loss: (0.0, 0.0),
                lookup: Lookup::System,
                any_address: false,
                landscape: true,
                guest: None,
                agent: None,
            },
            listener,
            sink,
        )
    }

    /// Starts a session as a guest, with an invite's `link` and the name
    /// this device gives itself: Join as a Guest's last step, once the
    /// computer has let this device in (`FlowKind::JoinAsGuest` hands the
    /// app both, in `Effect::OpenGuest`). `computer` is what to call the
    /// computer in messages. The session is one of this library's like
    /// any other, with less in it: the picture, the sound, one game
    /// controller, and the keyboard and mouse only while the owner lets
    /// this guest use them (`Session::guest_seat`). It needs no fleet.
    pub fn connect_guest(
        self: Arc<Self>,
        computer: String,
        link: String,
        name: String,
        options: ConnectOptions,
        listener: Arc<dyn SessionListener>,
    ) -> Arc<Session> {
        let codecs = options.codecs.iter().map(|&c| c.into()).collect();
        let codecs_hw = options.hardware_codecs.iter().map(|&c| c.into()).collect();
        let codecs_444 = options.codecs_444.iter().map(|&c| c.into()).collect();
        let h264_recovery = options.h264_recovery;
        let sink = Box::new(nal::ForApp::new(listener.clone()));
        start(
            self,
            Start {
                name: computer,
                address: String::new(),
                options,
                codecs,
                codecs_444,
                codecs_hw,
                scaled_hevc: true,
                h264_recovery,
                // The system's own decoder shows every profile at once.
                h264_baseline: false,
                gamepads: true,
                focus_hints: false,
                remembered: None,
                screens: None,
                show: None,
                privacy: None,
                loss: (0.0, 0.0),
                lookup: Lookup::System,
                any_address: true,
                landscape: true,
                guest: Some(guest::ticket(&link, &name)),
                agent: None,
            },
            listener,
            sink,
        )
    }
}

/// Whose session it is: this device's key and fleet, read afresh for every
/// attempt (a device that left its fleet comes back with a new key).
pub(crate) trait Seat: Send + Sync + 'static {
    fn identity(&self) -> Arc<Identity>;
    fn fleet(&self) -> pace_network::fleet::FleetDir;
    /// What waking a computer of the fleet takes here, if this device can.
    fn waker(&self) -> Option<native::Waker>;
    /// Where the last pictures of the fleet's computers are kept.
    fn pictures(&self) -> Option<Arc<pictures::Keeper>>;
}

impl Seat for Device {
    fn identity(&self) -> Arc<Identity> {
        Device::identity(self)
    }

    fn fleet(&self) -> pace_network::fleet::FleetDir {
        self.fleet_dir()
    }

    fn waker(&self) -> Option<native::Waker> {
        Some(native::Waker {
            paths: self.paths(),
            resolver: self.resolver(),
        })
    }

    fn pictures(&self) -> Option<Arc<pictures::Keeper>> {
        Some(Device::pictures(self))
    }
}

/// A QR code's squares, for an app whose system draws none itself
/// (Android): `width` squares a side, row by row, 1 where a square is
/// dark. Without the quiet zone, which the app leaves around it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct QrModules {
    /// How many squares a side.
    pub width: u32,
    /// The squares, row by row: 1 where one is dark.
    pub dark: Vec<u8>,
}

/// The QR code of `text` (a join code), as the desktop app draws it;
/// `None` for text too long for one.
#[uniffi::export]
pub fn qr_modules(text: String) -> Option<QrModules> {
    let (width, modules) = pace_cli::qr_modules(&text).ok()?;
    Some(QrModules {
        width: width as u32,
        dark: modules.into_iter().map(u8::from).collect(),
    })
}

/// How the app starts the Tailscale built into it, on a phone: the node
/// is Go code the app carries (`go/tailnet`, through gomobile), and this
/// library reaches it once it runs. A desktop needs none: it starts the
/// program beside itself.
#[uniffi::export(with_foreign)]
pub trait TailnetNode: Send + Sync {
    /// Starts the node for the tailnet folder `dir`, if it is not
    /// running. An error is said to the person as it is.
    fn start(&self, dir: String) -> Result<(), ClientError>;
}

/// Gives this library the app's built-in Tailscale, and the device's own
/// name for it on the tailnet (a phone's host name says nothing). Call it
/// once, before a `Device` is opened.
#[uniffi::export]
pub fn set_tailnet_node(node: Arc<dyn TailnetNode>, device_name: String) {
    pace_network::tailnet::set_name(device_name);
    pace_network::node::set_starter(Arc::new(move |dir| {
        node.start(dir.display().to_string())
            .map_err(|e| std::io::Error::other(e.to_string()))
    }));
}

/// The DNS-SD service type the fleet's computers announce on a local
/// network (`_paceremote._udp`): what a phone's own browser (Bonjour,
/// NsdManager) looks for.
#[uniffi::export]
pub fn lan_service_type() -> String {
    pace_network::lan::SERVICE_TYPE.to_owned()
}

/// A phone's browser found a computer announcing itself on the local
/// network: its service's instance `name`, and an address and port it
/// resolved to. Nothing found is trusted: it is only where to try
/// (`pace_network::lan`).
#[uniffi::export]
pub fn lan_found(name: String, host: String, port: u16) {
    pace_network::lan::found_by_system(&name, &host, port);
}

/// The computer announcing `name` took its announcement back.
#[uniffi::export]
pub fn lan_lost(name: String) {
    pace_network::lan::lost(&name);
}
