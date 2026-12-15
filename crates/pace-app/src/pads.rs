//! This computer's game controllers, played on the screen that has the
//! keyboard.
//!
//! They are read through SDL, as the viewer's window reads them
//! (`pace_viewer::gamepad`). The window here is not SDL's, so nothing
//! wakes it when a controller changes, and drawing the whole window every
//! few milliseconds to look at them cost a still screen its rest. On Linux
//! and Windows a thread of their own looks at them instead, and the
//! window is drawn again only when a controller has something to say to
//! the person. A Mac hears of controllers through the main thread's run
//! loop, so there they stay on the window's thread, read as it draws.

use pace_client::Session;
use pace_viewer::gamepad::PadWord;
use std::sync::Arc;

/// The session the controllers play on, and whether input reaches its
/// host now.
pub type On = Option<(Arc<Session>, bool)>;

/// How many controllers are connected here, for the screen's bar.
static CONNECTED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many game controllers are connected to this computer now.
pub fn connected() -> usize {
    CONNECTED.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_connected(n: usize) {
    CONNECTED.store(n, std::sync::atomic::Ordering::Relaxed);
}

fn same(a: &On, b: &On) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some((a, a_live)), Some((b, b_live))) => Arc::ptr_eq(a, b) && a_live == b_live,
        _ => false,
    }
}

#[cfg(not(target_os = "macos"))]
pub use threaded::Pads;

#[cfg(target_os = "macos")]
pub use inline::Pads;

#[cfg(not(target_os = "macos"))]
mod threaded {
    use super::{On, PadWord, same};
    use pace_viewer::{gamepad::Gamepads, sdl3};
    use std::{
        sync::mpsc::{self, RecvTimeoutError, TryRecvError},
        time::{Duration, Instant},
    };

    /// How often the controllers are looked at while a host has them. The
    /// session sends a stick at most 250 times a second.
    const LOOK: Duration = Duration::from_millis(4);

    /// How often while none has: only a controller arriving or leaving is
    /// news then.
    const REST: Duration = Duration::from_millis(250);

    enum Word {
        On(On),
        Hear(PadWord),
    }

    /// SDL's controllers, on their way to the thread that reads them.
    struct Sent(Gamepads, sdl3::EventPump, sdl3::Sdl);

    // SAFETY: the `sdl3` crate keeps these on the thread that started SDL
    // for two reasons, and neither holds here. SDL's events must be pumped
    // on the thread of its video subsystem, which this app never starts
    // (the window is winit's); its joystick layer takes its own lock and
    // is made to be read from any one thread. And a subsystem's count is
    // not atomic, so it must not be dropped beside another thread starting
    // or stopping one: the thread below never drops these, it forgets
    // them. They are made on the window's thread, where sound also starts
    // SDL, and are used by the one thread they are sent to and no other.
    unsafe impl Send for Sent {}

    pub struct Pads {
        words: mpsc::Sender<Word>,
        notices: mpsc::Receiver<String>,
        /// What the thread was last told.
        on: On,
    }

    impl Pads {
        /// Starts reading the controllers. `None` when SDL's gamepad layer
        /// cannot start; the app goes on with none.
        pub fn start(ctx: &eframe::egui::Context) -> Option<Self> {
            // Windows: SDL hears of controllers arriving, and reads some
            // of them, through window messages, which a thread of its own
            // takes when the thread that reads them has no window.
            #[cfg(windows)]
            sdl3::hint::set("SDL_JOYSTICK_THREAD", "1");
            let sdl = sdl3::init()
                .inspect_err(|e| tracing::warn!("no game controllers: {e}"))
                .ok()?;
            let pump = sdl
                .event_pump()
                .inspect_err(|e| tracing::warn!("no game controllers: {e}"))
                .ok()?;
            let pads = Gamepads::new(&sdl)?;
            let sent = Sent(pads, pump, sdl);
            let (words, heard) = mpsc::channel();
            let (say, notices) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::Builder::new()
                .name("controllers".into())
                .spawn(move || read(sent, heard, say, ctx))
                .inspect_err(|e| tracing::warn!("no game controllers: {e}"))
                .ok()?;
            Some(Self {
                words,
                notices,
                on: None,
            })
        }

        /// Gives the controllers to `on`, with what its host said of them,
        /// and returns what they have to tell the person.
        pub fn play(&mut self, on: On, words: Vec<PadWord>) -> Vec<String> {
            if !same(&self.on, &on) {
                self.on = on.clone();
                let _ = self.words.send(Word::On(on));
            }
            for word in words {
                let _ = self.words.send(Word::Hear(word));
            }
            self.notices.try_iter().collect()
        }
    }

    fn read(
        sent: Sent,
        heard: mpsc::Receiver<Word>,
        say: mpsc::Sender<String>,
        ctx: eframe::egui::Context,
    ) {
        let Sent(mut pads, mut pump, sdl) = sent;
        let mut on: On = None;
        let mut asks = Vec::new();
        let mut word = None;
        'read: loop {
            // What the window said since the last look.
            loop {
                match word.take().map(Ok).unwrap_or_else(|| heard.try_recv()) {
                    Ok(Word::On(next)) => {
                        // The session they were on lets go of them when
                        // another takes them.
                        if let Some((old, _)) = &on
                            && !next
                                .as_ref()
                                .is_some_and(|(new, _)| std::sync::Arc::ptr_eq(old, new))
                        {
                            pads.release_all(old);
                        }
                        on = next;
                    }
                    Ok(Word::Hear(word)) => pads.hear(word),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => break 'read,
                }
            }
            for event in pump.poll_iter() {
                if let Some(text) = pads.on_event(&event, on.as_ref().map(|(s, _)| &**s)) {
                    let _ = say.send(text);
                    ctx.request_repaint();
                }
            }
            if pads.count() != super::connected() {
                super::set_connected(pads.count());
                ctx.request_repaint();
            }
            if let Some((session, live)) = &on {
                pads.tick(Instant::now(), *live, false, session, &mut asks);
                // The app has no bar for a controller to open.
                asks.clear();
            }
            // A controller in a host's hands is looked at again shortly;
            // otherwise the thread rests until the window has a word.
            if pads.count() > 0 && on.as_ref().is_some_and(|(_, live)| *live) {
                std::thread::sleep(LOOK);
            } else {
                match heard.recv_timeout(REST) {
                    Ok(next) => word = Some(next),
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        // See `Sent`: these are not dropped off the window's thread.
        std::mem::forget((pads, pump, sdl));
    }
}

#[cfg(target_os = "macos")]
mod inline {
    use super::{On, PadWord, same};
    use pace_viewer::{gamepad::Gamepads, sdl3};
    use std::time::{Duration, Instant};

    pub struct Pads {
        pads: Gamepads,
        pump: sdl3::EventPump,
        _sdl: sdl3::Sdl,
        ctx: eframe::egui::Context,
        on: On,
    }

    /// Wakes the window's event loop again after SDL has read the
    /// controllers.
    ///
    /// SDL runs the main thread's run loop in a mode of its own to hear of
    /// controllers, and that takes the loop's one pending wake without
    /// serving what the wake was for. A repaint asked for earlier in the
    /// same frame then waits for the next input, and egui asks for no
    /// other while that one is pending, so a live picture freezes.
    fn restore_wake() {
        use std::ffi::c_void;
        #[link(name = "CoreFoundation", kind = "framework")]
        unsafe extern "C" {
            fn CFRunLoopGetMain() -> *mut c_void;
            fn CFRunLoopWakeUp(run_loop: *mut c_void);
        }
        // SAFETY: the main run loop exists for the life of the process,
        // and waking a run loop is allowed from any thread at any time.
        unsafe { CFRunLoopWakeUp(CFRunLoopGetMain()) }
    }

    impl Pads {
        /// Starts reading the controllers. `None` when SDL's gamepad layer
        /// cannot start; the app goes on with none.
        pub fn start(ctx: &eframe::egui::Context) -> Option<Self> {
            let started = sdl3::init().and_then(|sdl| {
                let pump = sdl.event_pump()?;
                Ok((sdl, pump))
            });
            let pads = match started {
                Ok((sdl, pump)) => Gamepads::new(&sdl).map(|pads| Self {
                    pads,
                    pump,
                    _sdl: sdl,
                    ctx: ctx.clone(),
                    on: None,
                }),
                Err(e) => {
                    tracing::warn!("no game controllers: {e}");
                    None
                }
            };
            restore_wake();
            pads
        }

        /// Gives the controllers to `on`, with what its host said of them,
        /// and returns what they have to tell the person.
        pub fn play(&mut self, on: On, words: Vec<PadWord>) -> Vec<String> {
            // The session they were on lets go of them when another takes
            // them.
            if !same(&self.on, &on) {
                if let Some((old, _)) = &self.on
                    && !on
                        .as_ref()
                        .is_some_and(|(new, _)| std::sync::Arc::ptr_eq(old, new))
                {
                    self.pads.release_all(old);
                }
                self.on = on;
            }
            let mut notices = Vec::new();
            for event in self.pump.poll_iter() {
                let session = self.on.as_ref().map(|(s, _)| &**s);
                notices.extend(self.pads.on_event(&event, session));
            }
            restore_wake();
            super::set_connected(self.pads.count());
            if let Some((session, live)) = &self.on {
                let mut asks = Vec::new();
                self.pads
                    .tick(Instant::now(), *live, false, session, &mut asks);
                for word in words {
                    self.pads.hear(word);
                }
                // Controllers are read as fast as they change, not once a
                // frame of a still screen.
                if self.pads.count() > 0 {
                    self.ctx.request_repaint_after(Duration::from_millis(8));
                }
            }
            notices
        }
    }
}
