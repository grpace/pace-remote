//! What the system is asked for while a stream runs, so that a picture, a
//! key press or a sound is not kept waiting behind other work: the threads
//! they pass through run soon after they are woken ([`raise`]), and the
//! program is not slowed down for being in the background ([`Streaming`]).
//!
//! **Sooner, not more.** A host shares its computer with the game it
//! streams, so nothing here takes a class that runs until it chooses to
//! stop (`SCHED_FIFO`, `TIME_CRITICAL`, a Mac's time constraint policy):
//! a fault in such a thread hangs the machine. The threads work a
//! fraction of a frame and wait for the rest of it, and what is asked for
//! is that they start on time:
//!
//! - Linux: a short slice, which has the scheduler run the thread at once
//!   when it wakes and gives it no larger a share (since 6.12, for
//!   anyone), and a nice level of a few steps where that is allowed: the
//!   package's system service is, and a person's own programs are through
//!   RealtimeKit, which desktops have for their sound server. Its timers
//!   go off when due and not up to 50 us later.
//! - Windows: the Multimedia Class Scheduler, which raises a thread and
//!   lowers it again once it has used its share of the processor.
//! - macOS, iOS: the class for what a person is interacting with.
//! - Android: the nice levels the system uses for its own display and
//!   sound threads, which an app may set on its own.
//!
//! Every request is a wish: refused, the thread runs as it did.

/// What a thread carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// Pictures and input: capture, encode, send, receive, decode, show.
    Picture,
    /// Sound, which is heard to stutter before a picture is seen to.
    Sound,
}

/// Has the calling thread run soon after it wakes, for as long as it
/// lives. Threads and programs it starts are not raised with it, except
/// under systemd's `RestrictRealtime`: those that do slow work ask for
/// [`usual`].
///
/// For a thread that waits most of the time. One that encodes in software
/// asks for [`prompt`] alone.
pub fn raise(work: Work) {
    imp::raise(work);
}

/// The part of [`raise`] that takes no processor time from anyone: for a
/// thread with a lot of work to do beside a game.
pub fn prompt() {
    imp::prompt();
}

/// The program's own priority again, for a thread that does slow work and
/// may have been started by one that is raised.
pub fn usual() {
    #[cfg(target_os = "linux")]
    imp::usual();
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Work;
    use std::sync::OnceLock;

    /// The nice level the program was started at: what the first thread to
    /// ask for anything had before it did.
    fn started_at() -> i32 {
        static NICE: OnceLock<i32> = OnceLock::new();
        *NICE.get_or_init(own_nice)
    }

    pub(super) fn usual() {
        let nice = started_at();
        if own_nice() < nice {
            // SAFETY: plain numbers; 0 is the calling thread. Going back
            // up is always allowed.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) };
        }
    }

    /// Under PipeWire's own (-11): the desktop's sound goes first.
    fn nice(work: Work) -> i32 {
        match work {
            Work::Picture => -5,
            Work::Sound => -10,
        }
    }

    /// The processor time a thread asks for at once, in nanoseconds. The
    /// kernel's own is 2.8 ms on eight processors and up, and a thread
    /// that wakes does not interrupt one with a shorter slice than its own.
    const SLICE_NS: u64 = 500_000;

    pub(super) fn raise(work: Work) {
        prompt();
        let nice = nice(work).min(started_at());
        // SAFETY: gettid has no arguments and cannot fail.
        let thread = unsafe { libc::gettid() };
        // A program someone started further ahead stays there.
        if own_nice() <= nice || set(thread, nice) {
            return;
        }
        // RealtimeKit answers over the system bus: not waited for here.
        let _ =
            std::thread::Builder::new()
                .name("pace-rtkit".into())
                .spawn(move || match ask_rtkit(thread, nice) {
                    // As it raises a thread, it leaves what that thread starts
                    // raised too: set again, so it is not.
                    Ok(()) => drop(set(thread, nice)),
                    Err(e) => tracing::debug!("a frame thread stays at the usual priority: {e}"),
                });
    }

    pub(super) fn prompt() {
        usual();
        // SAFETY: both calls are about the calling thread and take plain
        // numbers.
        unsafe {
            libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong, 0, 0, 0);
            set(libc::gettid(), own_nice());
        }
    }

    fn own_nice() -> i32 {
        // SAFETY: plain numbers; it cannot fail for the calling thread.
        unsafe { libc::getpriority(libc::PRIO_PROCESS, 0 as libc::id_t) }
    }

    /// Gives `thread` the short slice and `nice`, or `nice` alone: systemd's
    /// `RestrictRealtime`, which the package's system service has, refuses
    /// `sched_setattr` whatever it asks for. False when that nice level is
    /// not allowed.
    fn set(thread: libc::pid_t, nice: i32) -> bool {
        // SAFETY: zeros are a valid sched_attr.
        let mut attr: libc::sched_attr = unsafe { std::mem::zeroed() };
        attr.size = size_of::<libc::sched_attr>() as u32;
        attr.sched_policy = libc::SCHED_OTHER as u32;
        // A shell started from here is no part of the frame path.
        attr.sched_flags = libc::SCHED_FLAG_RESET_ON_FORK as u64;
        attr.sched_nice = nice;
        attr.sched_runtime = SLICE_NS;
        // SAFETY: a sched_attr of the size it names, read during the call;
        // then plain numbers.
        unsafe {
            libc::syscall(libc::SYS_sched_setattr, thread, &raw const attr, 0u32) == 0
                || libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, nice) == 0
        }
    }

    fn ask_rtkit(thread: libc::pid_t, nice: i32) -> zbus::Result<()> {
        zbus::blocking::Connection::system()?
            .call_method(
                Some("org.freedesktop.RealtimeKit1"),
                "/org/freedesktop/RealtimeKit1",
                Some("org.freedesktop.RealtimeKit1"),
                "MakeThreadHighPriority",
                &(thread as u64, nice),
            )
            .map(|_| ())
    }
}

#[cfg(target_os = "android")]
mod imp {
    use super::Work;

    pub(super) fn raise(work: Work) {
        // `THREAD_PRIORITY_URGENT_DISPLAY` and `THREAD_PRIORITY_AUDIO`.
        let nice = match work {
            Work::Picture => -8,
            Work::Sound => -16,
        };
        prompt();
        // SAFETY: plain numbers; 0 is the calling thread. One the app's main
        // thread made may have its higher level already.
        unsafe {
            if libc::getpriority(libc::PRIO_PROCESS, 0) > nice {
                libc::setpriority(libc::PRIO_PROCESS, 0, nice);
            }
        }
    }

    // `sched_setattr` is left alone: an app that makes a system call its
    // sandbox does not list is killed.
    pub(super) fn prompt() {
        // SAFETY: plain numbers, about the calling thread.
        unsafe { libc::prctl(libc::PR_SET_TIMERSLACK, 1 as libc::c_ulong, 0, 0, 0) };
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod imp {
    use super::Work;

    pub(super) fn raise(_: Work) {
        // SAFETY: a class Apple defines and a priority within it, about
        // the calling thread.
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0);
        }
    }

    /// The class below: a thread with none is moved to the efficiency
    /// cores while others are busy.
    pub(super) fn prompt() {
        // SAFETY: as above.
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0);
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::Work;
    use windows::{
        Win32::System::Threading::{
            AvSetMmThreadCharacteristicsW, GetCurrentThread, SetThreadPriority,
            THREAD_PRIORITY_ABOVE_NORMAL,
        },
        core::w,
    };

    pub(super) fn raise(work: Work) {
        let task = match work {
            Work::Picture => w!("Capture"),
            Work::Sound => w!("Audio"),
        };
        let mut index = 0;
        // SAFETY: a task's name and a local that starts at 0, as a new
        // task asks; the thread leaves the task when it ends. The second
        // call is about the calling thread.
        unsafe {
            if AvSetMmThreadCharacteristicsW(task, &mut index).is_err() {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
            }
        }
    }

    pub(super) fn prompt() {}
}

/// Held while this program has a stream open, on either end. Any number at
/// once are one to the system, and the last one dropped gives back what
/// was asked for.
///
/// - macOS: the program is doing what a person asked for and where delay
///   shows, so App Nap leaves its timers and its share alone. It keeps
///   neither the screen nor the computer awake.
/// - Windows: the program is not run slowly for being out of sight, and
///   its timers keep their resolution; and Wi-Fi is in the mode for
///   streaming, where it does not leave the channel to look for other
///   networks.
#[derive(Debug)]
pub struct Streaming(());

#[cfg(any(windows, target_os = "macos"))]
static OPEN: std::sync::Mutex<(usize, Option<asked::Asked>)> = std::sync::Mutex::new((0, None));

impl Streaming {
    pub fn begin() -> Self {
        #[cfg(any(windows, target_os = "macos"))]
        crate::write_behind(|| {
            let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
            open.0 += 1;
            if open.1.is_none() {
                open.1 = Some(asked::Asked::new());
            }
        });
        Self(())
    }
}

impl Drop for Streaming {
    fn drop(&mut self) {
        #[cfg(any(windows, target_os = "macos"))]
        crate::write_behind(|| {
            let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
            open.0 = open.0.saturating_sub(1);
            if open.0 == 0 {
                open.1 = None;
            }
        });
    }
}

#[cfg(target_os = "macos")]
mod asked {
    use objc2::{rc::Retained, runtime::ProtocolObject};
    use objc2_foundation::{NSActivityOptions, NSObjectProtocol, NSProcessInfo, NSString};

    #[derive(Debug)]
    pub(super) struct Asked(Retained<ProtocolObject<dyn NSObjectProtocol>>);
    // SAFETY: the token is only ever handed back to NSProcessInfo, whose
    // activities may be begun and ended on any thread.
    unsafe impl Send for Asked {}

    impl Asked {
        pub(super) fn new() -> Self {
            Self(
                NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep
                        | NSActivityOptions::LatencyCritical,
                    &NSString::from_str("Streaming a screen"),
                ),
            )
        }
    }

    impl Drop for Asked {
        fn drop(&mut self) {
            // SAFETY: the token `beginActivity` returned, ended once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
        }
    }
}

#[cfg(windows)]
mod asked {
    use std::ffi::c_void;
    use windows::{
        Win32::{
            Foundation::HANDLE,
            NetworkManagement::WiFi::{
                WLAN_INTERFACE_INFO_LIST, WLAN_INTF_OPCODE, wlan_intf_opcode_media_streaming_mode,
            },
            System::{
                LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
                Threading::{
                    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                    PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                    PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
                    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
                },
            },
        },
        core::{BOOL, GUID, s, w},
    };

    #[derive(Debug)]
    pub(super) struct Asked {
        /// Gives the mode back when this is dropped.
        _wifi: Option<Wifi>,
    }

    impl Asked {
        pub(super) fn new() -> Self {
            throttled(false);
            Self {
                _wifi: Wifi::streaming(),
            }
        }
    }

    impl Drop for Asked {
        fn drop(&mut self) {
            throttled(true);
        }
    }

    /// Whether Windows may choose to run this program slowly and round
    /// its timers, as it does for one out of sight.
    fn throttled(may: bool) {
        let ours = if may {
            0
        } else {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION
        };
        let set = |mask| {
            let state = PROCESS_POWER_THROTTLING_STATE {
                Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
                ControlMask: mask,
                StateMask: 0,
            };
            // SAFETY: the structure this class takes, with its size.
            unsafe {
                SetProcessInformation(
                    GetCurrentProcess(),
                    ProcessPowerThrottling,
                    (&raw const state).cast(),
                    size_of_val(&state) as u32,
                )
            }
        };
        // Windows 10 knows only the first of the two.
        if set(ours).is_err() && !may {
            let _ = set(PROCESS_POWER_THROTTLING_EXECUTION_SPEED);
        }
    }

    type Open = unsafe extern "system" fn(u32, *const c_void, *mut u32, *mut HANDLE) -> u32;
    type Enum =
        unsafe extern "system" fn(HANDLE, *const c_void, *mut *mut WLAN_INTERFACE_INFO_LIST) -> u32;
    type Set = unsafe extern "system" fn(
        HANDLE,
        *const GUID,
        WLAN_INTF_OPCODE,
        u32,
        *const c_void,
        *const c_void,
    ) -> u32;
    type Close = unsafe extern "system" fn(HANDLE, *const c_void) -> u32;
    type Free = unsafe extern "system" fn(*const c_void);

    /// The Wi-Fi adapters put in the mode for streaming, taken out of it
    /// when this is dropped, and the handle that asked.
    pub(super) struct Wifi {
        handle: HANDLE,
        adapters: Vec<GUID>,
        set: Set,
        close: Close,
    }
    // SAFETY: a WLAN handle may be used from any thread.
    unsafe impl Send for Wifi {}

    impl std::fmt::Debug for Wifi {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "Wifi({} adapters)", self.adapters.len())
        }
    }

    impl Wifi {
        /// `None` with no Wi-Fi here, or no service for it: Windows Server
        /// has the library only as a feature someone added, so it is asked
        /// for by name.
        fn streaming() -> Option<Self> {
            // SAFETY: a system library by its fixed name, from the system
            // folder alone; the functions have the types wlanapi.h gives
            // them, the out-pointers are to locals, and the list is read
            // within the count it states and then freed once.
            unsafe {
                let library =
                    LoadLibraryExW(w!("wlanapi.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
                let open: Open =
                    std::mem::transmute(GetProcAddress(library, s!("WlanOpenHandle"))?);
                let list: Enum =
                    std::mem::transmute(GetProcAddress(library, s!("WlanEnumInterfaces"))?);
                let set: Set =
                    std::mem::transmute(GetProcAddress(library, s!("WlanSetInterface"))?);
                let close: Close =
                    std::mem::transmute(GetProcAddress(library, s!("WlanCloseHandle"))?);
                let free: Free =
                    std::mem::transmute(GetProcAddress(library, s!("WlanFreeMemory"))?);

                let (mut version, mut handle) = (0, HANDLE::default());
                if open(2, std::ptr::null(), &mut version, &mut handle) != 0 {
                    return None;
                }
                let mut wifi = Self {
                    handle,
                    adapters: Vec::new(),
                    set,
                    close,
                };
                let mut found: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
                if list(handle, std::ptr::null(), &mut found) == 0 && !found.is_null() {
                    let first = (&raw const (*found).InterfaceInfo)
                        .cast::<windows::Win32::NetworkManagement::WiFi::WLAN_INTERFACE_INFO>(
                    );
                    for n in 0..(*found).dwNumberOfItems as usize {
                        let adapter = (*first.add(n)).InterfaceGuid;
                        if wifi.mode(&adapter, true) {
                            wifi.adapters.push(adapter);
                        }
                    }
                    free(found.cast());
                }
                Some(wifi)
            }
        }

        fn mode(&self, adapter: &GUID, streaming: bool) -> bool {
            let on = BOOL::from(streaming);
            // SAFETY: an open handle, an adapter it listed, and the BOOL
            // this setting takes, with its size.
            let said = unsafe {
                (self.set)(
                    self.handle,
                    adapter,
                    wlan_intf_opcode_media_streaming_mode,
                    size_of::<BOOL>() as u32,
                    (&raw const on).cast(),
                    std::ptr::null(),
                )
            };
            if said != 0 {
                tracing::debug!("Wi-Fi's streaming mode was not changed (error {said})");
            }
            said == 0
        }
    }

    impl Drop for Wifi {
        fn drop(&mut self) {
            for adapter in &self.adapters {
                self.mode(adapter, false);
            }
            // SAFETY: opened by `streaming`, closed once.
            unsafe { (self.close)(self.handle, std::ptr::null()) };
        }
    }
}

/// Has the GPU take this program's work before a game's (Windows): a
/// game that keeps the GPU full would otherwise have the copy and the
/// encode of each frame wait behind its own drawing. Both are a fraction
/// of a millisecond. The class above it (real time) can hang a GPU that
/// schedules itself, and is not used.
#[cfg(windows)]
pub fn gpu_first() {
    /// `D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH`.
    const HIGH: i32 = 4;
    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn D3DKMTSetProcessSchedulingPriorityClass(
            process: windows::Win32::Foundation::HANDLE,
            class: i32,
        ) -> i32;
    }
    // SAFETY: this process's own handle and a class Windows defines.
    let said = unsafe {
        D3DKMTSetProcessSchedulingPriorityClass(
            windows::Win32::System::Threading::GetCurrentProcess(),
            HIGH,
        )
    };
    if said != 0 {
        tracing::debug!("the GPU's priority was not changed (status {said:#x})");
    }
}
