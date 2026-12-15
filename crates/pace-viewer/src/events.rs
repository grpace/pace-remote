//! What a session says, queued for the thread that draws it. The session
//! (`pace_client`) calls its listener on its own threads; a window reads
//! the queue once a pass.

use pace_client::{
    ControllerListener, CursorImage, DraggedItem, FilesOutcome, FilesProgress, FocusHint,
    HostScreen, NotCarried, SessionListener, SessionState, VideoFrame,
};
use std::sync::{Arc, mpsc};

/// One thing a session said: what [`Bridge`] queues for the thread that
/// draws.
pub enum Event {
    /// The session's state changed: connecting, streaming, ended.
    State(SessionState),
    /// The remote pointer changed shape.
    Cursor(CursorImage),
    /// The host's own screen changed to something worth saying (its
    /// sign-in screen, its lock screen, a prompt, the desktop again): the
    /// two lines to show.
    Showing([String; 2]),
    /// What the host shares, after each connect.
    Sharing {
        /// The clipboard is shared.
        clipboard: bool,
        /// Files can be sent and fetched.
        files: bool,
    },
    /// Something was copied on the host.
    HostClipboard {
        /// The text copied, when there is text.
        text: Option<String>,
        /// The picture copied, as a PNG, when there is one.
        png: Option<Vec<u8>>,
    },
    /// Something copied on the host did not come (`alone`: none of it).
    NotCarried {
        /// Why it did not come.
        why: NotCarried,
        /// Nothing of the copy came, not only one kind of it.
        alone: bool,
    },
    /// A paste waited for a copy from the other side and did not get it.
    PasteFailed {
        /// The paste was on the host, of something copied here.
        on_host: bool,
        /// Why, in words to show.
        why: String,
    },
    /// What is being dragged on the host, or why it cannot say.
    Dragged {
        /// The host's number for this drag.
        serial: u64,
        /// What is being dragged.
        items: Vec<DraggedItem>,
        /// Why the host cannot say, when it cannot.
        why_not: Option<String>,
    },
    /// How far files being sent or fetched have come.
    FilesProgress(FilesProgress),
    /// Sending or fetching files ended, and how.
    FilesSent(FilesOutcome),
    /// Rumble for the controller in `slot`.
    Rumble {
        /// The controller's slot on the host.
        slot: u8,
        /// The low-frequency motor's strength.
        low: u16,
        /// The high-frequency motor's strength.
        high: u16,
        /// For how long, in milliseconds.
        ms: u16,
    },
    /// What the host presents of the controller in `slot`.
    PadFeatures {
        /// The controller's slot on the host.
        slot: u8,
        /// The host presents its motion sensors.
        motion: bool,
        /// The host presents its touchpad.
        touchpad: bool,
    },
    /// A game set the light of the controller in `slot`.
    PadLight {
        /// The controller's slot on the host.
        slot: u8,
        /// Red, 0 to 255.
        red: u8,
        /// Green, 0 to 255.
        green: u8,
        /// Blue, 0 to 255.
        blue: u8,
    },
}

/// The listener a desktop session is started with: everything goes to the
/// queue, and `woke` is called after each so a sleeping interface thread
/// looks.
pub struct Bridge {
    tx: mpsc::Sender<Event>,
    woke: Box<dyn Fn() + Send + Sync>,
}

impl Bridge {
    /// A listener and the queue it fills. `woke` is called after each event,
    /// on the session's threads.
    pub fn new(woke: impl Fn() + Send + Sync + 'static) -> (Arc<Self>, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        (
            Arc::new(Self {
                tx,
                woke: Box::new(woke),
            }),
            rx,
        )
    }

    fn put(&self, event: Event) {
        let _ = self.tx.send(event);
        (self.woke)();
    }
}

impl SessionListener for Bridge {
    fn state_changed(&self, state: SessionState) {
        self.put(Event::State(state));
    }

    /// A desktop's video goes to its decoder (`crate::pipeline`).
    fn frame(&self, _frame: VideoFrame) -> bool {
        false
    }

    /// Nor does this: its decoder hears it as its frames come.
    fn upcoming(&self, _id: u32, _start: VideoFrame) {}

    fn cursor(&self, cursor: CursorImage) {
        self.put(Event::Cursor(cursor));
    }

    /// For a phone's keyboard.
    fn focus(&self, _hint: FocusHint) {}

    fn showing(&self, _screen: HostScreen, title: String, detail: String) {
        self.put(Event::Showing([title, detail]));
    }

    fn sharing(&self, clipboard: bool, files: bool) {
        self.put(Event::Sharing { clipboard, files });
    }

    fn host_clipboard(&self, text: Option<String>, png: Option<Vec<u8>>) {
        self.put(Event::HostClipboard { text, png });
    }

    fn host_clipboard_not_carried(&self, why: NotCarried, alone: bool) {
        self.put(Event::NotCarried { why, alone });
    }

    fn paste_failed(&self, on_host: bool, why: String) {
        self.put(Event::PasteFailed { on_host, why });
    }

    fn dragged(&self, serial: u64, items: Vec<DraggedItem>, why_not: Option<String>) {
        self.put(Event::Dragged {
            serial,
            items,
            why_not,
        });
    }

    fn files_progress(&self, progress: FilesProgress) {
        self.put(Event::FilesProgress(progress));
    }

    fn files_sent(&self, outcome: FilesOutcome) {
        self.put(Event::FilesSent(outcome));
    }
}

impl ControllerListener for Bridge {
    fn rumble(&self, slot: u8, low: u16, high: u16, duration_ms: u16) {
        self.put(Event::Rumble {
            slot,
            low,
            high,
            ms: duration_ms,
        });
    }

    fn features(&self, slot: u8, motion: bool, touchpad: bool) {
        self.put(Event::PadFeatures {
            slot,
            motion,
            touchpad,
        });
    }

    fn light(&self, slot: u8, red: u8, green: u8, blue: u8) {
        self.put(Event::PadLight {
            slot,
            red,
            green,
            blue,
        });
    }
}
