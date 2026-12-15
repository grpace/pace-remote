//! A viewer's microphone on this computer: what it sends plays into a
//! microphone of the host's own, which any program here can record from.
//!
//! On Linux it is a PipeWire source that exists while a viewer has it on.
//! The system service has no PipeWire of its own, so there the owner's
//! helper makes the source in the owner's session ([`helper_job`]) and the
//! service hands it the viewer's datagrams as they come
//! (`crate::system::remote::RemoteMicrophone`).
//! On a Mac it is Pace Remote Microphone, an audio server plug-in an
//! administrator adds with `pace share microphone on`
//! (`crate::macos::microphone_driver`): the host plays into the plug-in's
//! hidden feed device, and the microphone exists while it does. Windows has
//! no way to add a microphone without a kernel audio driver Microsoft has
//! signed, so a viewer asking one hears why not. One device's microphone at
//! a time: a second is told the first has it.

use pace_protocol::audio::AudioPacket;
use std::sync::atomic::{AtomicBool, Ordering};

/// Some device's microphone is on at this computer.
static HELD: AtomicBool = AtomicBool::new(false);

/// Why a host with this setting cannot carry a microphone, if so.
fn refused(args: &crate::audio::AudioArgs) -> Option<String> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Some(
            "this computer can't take a microphone yet: Windows needs an audio driver signed by \
             Microsoft for it"
                .to_owned(),
        );
    }
    if args.no_microphone {
        return Some("this computer's microphone setting is off".to_owned());
    }
    if pace_network::audio_off_by_environment() {
        return Some("sound is off on this computer".to_owned());
    }
    None
}

/// The microphone of one session. It goes when dropped.
pub struct Mic {
    #[cfg(target_os = "linux")]
    source: linux::Source,
    #[cfg(target_os = "macos")]
    source: mac::Source,
    /// [`Mic::close`] has closed it already.
    closed: bool,
}

impl Mic {
    /// Makes the microphone. `Err` is why not, in words for a person.
    pub fn open(args: &crate::audio::AudioArgs) -> Result<Self, String> {
        if let Some(why) = refused(args) {
            return Err(why);
        }
        if HELD.swap(true, Ordering::AcqRel) {
            return Err("another device's microphone is on at this computer".to_owned());
        }
        // The reasons are whole sentences: most say what to do.
        #[cfg(target_os = "linux")]
        let opened = linux::Source::open();
        #[cfg(target_os = "macos")]
        let opened = mac::Source::open();
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            match opened {
                Ok(source) => {
                    tracing::info!("a viewer's microphone is on, as Pace Remote Microphone");
                    Ok(Self {
                        source,
                        closed: false,
                    })
                }
                Err(e) => {
                    HELD.store(false, Ordering::Release);
                    Err(e)
                }
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            HELD.store(false, Ordering::Release);
            Err("this computer can't take a microphone".to_owned())
        }
    }

    /// One datagram of the viewer's sound.
    pub fn feed(&self, packet: &AudioPacket) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.source.feed(packet);
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = packet;
    }
}

impl Mic {
    /// Stops it and returns the rest of closing it, which waits for its
    /// thread and so belongs off a session's task: after that another
    /// device may have the microphone.
    fn stopped(&mut self) -> impl FnOnce() + Send + 'static + use<> {
        #[cfg(target_os = "linux")]
        let thread = self.source.stop();
        #[cfg(target_os = "macos")]
        let feed = self.source.stop();
        move || {
            #[cfg(target_os = "linux")]
            if let Some(thread) = thread {
                let _ = thread.join();
            }
            // Core Audio returns once its thread has stopped asking.
            #[cfg(target_os = "macos")]
            drop(feed);
            HELD.store(false, Ordering::Release);
            tracing::info!("a viewer's microphone is off");
        }
    }

    /// Closes it, waiting for its thread: from a blocking thread, when
    /// what comes next may be this microphone turned on again.
    pub fn close(mut self) {
        self.closed = true;
        self.stopped()();
    }
}

impl Drop for Mic {
    fn drop(&mut self) {
        // A session that ends with its microphone on drops it from the
        // thread its connection runs on, which waits for nothing.
        if !self.closed {
            pace_network::elsewhere(self.stopped());
        }
    }
}

/// The buffer a microphone's own thread fills from, and what the session's
/// thread leaves for it without waiting for that.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Sound {
    arrived: pace_sound::Inbox,
    jitter: std::sync::Mutex<pace_sound::Jitter>,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Sound {
    fn new() -> Result<Self, String> {
        Ok(Self {
            arrived: pace_sound::Inbox::default(),
            jitter: std::sync::Mutex::new(pace_sound::Jitter::new()?),
        })
    }
}

/// The system asks for samples, on the microphone's thread.
#[cfg(any(target_os = "linux", target_os = "macos"))]
unsafe extern "C" fn fill(user: *mut std::ffi::c_void, out: *mut f32, frames: u32) {
    use pace_protocol::audio::{CHANNELS, SAMPLE_RATE};
    // SAFETY: `user` is the `Sound` its source keeps alive until the system
    // has stopped calling this, and the system calls it from one thread at
    // a time. `out` holds `frames` of `CHANNELS` floats.
    let (sound, out) = unsafe {
        (
            &*(user as *const Sound),
            std::slice::from_raw_parts_mut(out, frames as usize * CHANNELS),
        )
    };
    match sound.jitter.lock() {
        // What the system holds ahead of this is about one period; the
        // sender's clock is not this one, and only the delay's report
        // reads it.
        Ok(mut jitter) => {
            let ahead_us = frames as u64 * 1_000_000 / SAMPLE_RATE as u64;
            jitter.take(&sound.arrived);
            jitter.fill(out, ahead_us, 0);
        }
        Err(_) => out.fill(0.0),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Sound, fill};
    use pace_protocol::audio::{AudioPacket, CHANNELS, MIC_FRAME_SAMPLES, SAMPLE_RATE};
    use std::{
        ffi::{CStr, c_char, c_int, c_void},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::JoinHandle,
    };

    const ERR_LEN: usize = 512;

    #[repr(C)]
    struct RawMic {
        _private: [u8; 0],
    }

    type Fill = unsafe extern "C" fn(*mut c_void, *mut f32, u32);

    unsafe extern "C" {
        fn pace_pwm_open(
            rate: u32,
            channels: u32,
            frames: u32,
            fill: Fill,
            user: *mut c_void,
            err: *mut c_char,
            errlen: usize,
        ) -> *mut RawMic;
        fn pace_pwm_iterate(
            p: *mut RawMic,
            timeout_ms: c_int,
            err: *mut c_char,
            errlen: usize,
        ) -> c_int;
        fn pace_pwm_close(p: *mut RawMic);
    }

    fn message(err: &[c_char]) -> String {
        // SAFETY: the shim NUL-terminates what it writes, and the buffer
        // starts zeroed.
        unsafe { CStr::from_ptr(err.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }

    /// The microphone: a PipeWire source made here, or, in the system
    /// service, one the owner's helper made in their session.
    pub enum Source {
        Here(Local),
        Owner(crate::system::remote::RemoteMicrophone),
    }

    impl Source {
        /// `Err` is the whole reason, in words for the person at the
        /// viewer.
        pub fn open() -> Result<Self, String> {
            if crate::system::in_service() {
                return crate::system::remote::RemoteMicrophone::open()
                    .map(Self::Owner)
                    .map_err(|e| format!("{e:#}"));
            }
            Local::open()
                .map(Self::Here)
                .map_err(|e| format!("this computer could not make a microphone: {e}"))
        }

        pub fn feed(&self, packet: &AudioPacket) {
            match self {
                Self::Here(local) => local.feed(packet),
                Self::Owner(owner) => owner.feed(packet),
            }
        }

        /// Tells its thread to stop, and returns it for whoever waits.
        pub fn stop(&mut self) -> Option<JoinHandle<()>> {
            match self {
                Self::Here(local) => local.stop(),
                Self::Owner(owner) => owner.stop(),
            }
        }
    }

    /// A PipeWire source in this process's own session.
    pub struct Local {
        sound: Arc<Sound>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    impl Local {
        pub fn open() -> Result<Self, String> {
            let sound = Arc::new(Sound::new()?);
            let stop = Arc::new(AtomicBool::new(false));
            let (opened_tx, opened) = mpsc::channel();
            let thread = {
                let (sound, stop) = (sound.clone(), stop.clone());
                std::thread::Builder::new()
                    .name("microphone".into())
                    .spawn(move || run(&sound, &stop, &opened_tx))
                    .map_err(|e| format!("cannot start its thread ({e})"))?
            };
            match opened.recv() {
                Ok(Ok(())) => Ok(Self {
                    sound,
                    stop,
                    thread: Some(thread),
                }),
                Ok(Err(e)) => {
                    let _ = thread.join();
                    Err(e)
                }
                Err(_) => {
                    let _ = thread.join();
                    Err("its thread stopped".to_owned())
                }
            }
        }

        pub fn feed(&self, packet: &AudioPacket) {
            self.sound.arrived.push(packet);
        }

        /// Tells the thread to stop, and returns it for whoever waits.
        pub fn stop(&mut self) -> Option<JoinHandle<()>> {
            self.stop.store(true, Ordering::Relaxed);
            self.thread.take()
        }
    }

    fn run(sound: &Arc<Sound>, stop: &AtomicBool, opened: &mpsc::Sender<Result<(), String>>) {
        let mut err = [0 as c_char; ERR_LEN];
        let user = Arc::as_ptr(sound) as *mut c_void;
        // SAFETY: `user` outlives the stream, which is closed below before
        // this function, and the `Arc` it borrows from, end; `err` is
        // writable for `ERR_LEN` bytes.
        let raw = unsafe {
            pace_pwm_open(
                SAMPLE_RATE,
                CHANNELS as u32,
                MIC_FRAME_SAMPLES as u32,
                fill,
                user,
                err.as_mut_ptr(),
                ERR_LEN,
            )
        };
        if raw.is_null() {
            let _ = opened.send(Err(message(&err)));
            return;
        }
        let _ = opened.send(Ok(()));
        while !stop.load(Ordering::Relaxed) {
            // SAFETY: `raw` is open until the close below, on this thread.
            if unsafe { pace_pwm_iterate(raw, 20, err.as_mut_ptr(), ERR_LEN) } < 0 {
                tracing::warn!("the microphone stopped: {}", message(&err));
                break;
            }
        }
        // SAFETY: opened above, closed once, on the thread that ran it.
        unsafe { pace_pwm_close(raw) };
    }
}

/// `pace-host helper-job microphone`, as the owner: makes the microphone
/// in their session when the system service asks, and plays into it the
/// viewer's datagrams the service passes on, until the connection closes,
/// which takes the microphone away.
#[cfg(target_os = "linux")]
pub fn helper_job(
    input: &mut impl std::io::Read,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    use crate::windows::wire::{self, Reply, Request};
    let mut payload = Vec::new();
    match wire::recv::<Request>(input, &mut payload)? {
        Request::OpenMicrophone => {}
        other => anyhow::bail!("the microphone job was asked for {other:?}"),
    }
    let mut source = match linux::Local::open() {
        Ok(source) => source,
        Err(e) => {
            let message = if e.starts_with("cannot connect to PipeWire") {
                format!(
                    "this computer could not make a microphone: its owner's sound (PipeWire) is \
                     not running ({e})"
                )
            } else {
                format!("this computer could not make a microphone in its owner's session: {e}")
            };
            wire::send(
                out,
                &Reply::Failed {
                    message,
                    ours: true,
                },
                &[],
            )?;
            return Ok(());
        }
    };
    wire::send(out, &Reply::Done { desktop: None }, &[])?;
    let ended = loop {
        match wire::recv::<Request>(input, &mut payload) {
            Ok(Request::MicrophoneSound) => {
                // A datagram that does not read as one is let go, as the
                // session lets go of one from the network.
                if let Some(packet) = AudioPacket::parse(&payload) {
                    source.feed(&packet);
                }
            }
            Ok(other) => {
                break Err(anyhow::anyhow!(
                    "the microphone job was asked for {other:?}"
                ));
            }
            Err(e) => break Err(e.into()),
        }
    };
    if let Some(thread) = source.stop() {
        let _ = thread.join();
    }
    ended
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{Sound, fill};
    use crate::macos::microphone_driver as driver;
    use pace_protocol::audio::{AudioPacket, CHANNELS, SAMPLE_RATE};
    use std::{
        ffi::{CStr, c_char, c_int, c_void},
        sync::Arc,
    };

    type Fill = unsafe extern "C" fn(*mut c_void, *mut f32, u32);

    unsafe extern "C" {
        fn pace_mic_feed_open(
            key: *const u8,
            keylen: usize,
            rate: u32,
            channels: u32,
            fill: Fill,
            user: *mut c_void,
            why: *mut c_int,
            err: *mut c_char,
            errlen: usize,
        ) -> *mut c_void;
        fn pace_mic_feed_close(feed: *mut c_void);
    }

    /// Core Audio playing into the plug-in's feed, and the sound it plays.
    /// Dropping it stops the playing, then lets the sound go.
    pub struct Feed {
        raw: *mut c_void,
        _sound: Arc<Sound>,
    }

    // SAFETY: the handle is only closed, once, from whichever thread drops
    // this; Core Audio's calls on it are thread-safe.
    unsafe impl Send for Feed {}

    impl Drop for Feed {
        fn drop(&mut self) {
            // SAFETY: opened by `pace_mic_feed_open`, closed once; after
            // this returns `fill` is not called again, and `_sound`, which
            // it reads, goes only after.
            unsafe { pace_mic_feed_close(self.raw) };
        }
    }

    pub struct Source {
        sound: Arc<Sound>,
        feed: Option<Feed>,
    }

    impl Source {
        /// `Err` is the whole reason, in words for the person at the
        /// viewer.
        pub fn open() -> Result<Self, String> {
            if !driver::allowed() {
                return Err("a stand-in machine does not use this Mac's microphone".to_owned());
            }
            let key = driver::my_key().map_err(|e| e.to_string())?;
            let sound = Arc::new(Sound::new()?);
            let mut err = [0 as c_char; 512];
            let mut why: c_int = 0;
            // SAFETY: `key` and `err` are valid for the call; the `Sound`
            // behind `user` is kept by the `Feed` made below until Core
            // Audio has stopped calling `fill`.
            let raw = unsafe {
                pace_mic_feed_open(
                    key.as_ptr(),
                    key.len(),
                    SAMPLE_RATE,
                    CHANNELS as u32,
                    fill,
                    Arc::as_ptr(&sound) as *mut c_void,
                    &mut why,
                    err.as_mut_ptr(),
                    err.len(),
                )
            };
            if raw.is_null() {
                // SAFETY: the shim NUL-terminates what it writes, and the
                // buffer starts zeroed.
                let said = unsafe { CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
                return Err(driver::why_not(why, &said));
            }
            Ok(Self {
                feed: Some(Feed {
                    raw,
                    _sound: sound.clone(),
                }),
                sound,
            })
        }

        pub fn feed(&self, packet: &AudioPacket) {
            self.sound.arrived.push(packet);
        }

        /// Hands over the playing, for whoever waits for it to stop.
        pub fn stop(&mut self) -> Option<Feed> {
            self.feed.take()
        }
    }
}
