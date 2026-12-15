//! This device's clipboard, for the screens the app shows: read when it
//! may have changed, and written with what a computer copied.
//!
//! Text and images (as PNG on the wire). No system tells a program that
//! the clipboard changed in the same way, so it is looked at: its text a
//! few times a second while a screen has the keyboard, its image when the
//! text changed or went away, and both whenever a screen takes the
//! keyboard. Each screen remembers the content its computer already has
//! (what it gave, or was offered), so nothing is offered back to where it
//! came from; what one computer copied is new to every other, which is
//! how a copy on one is pasted on another.
//!
//! Every read and write happens on a thread of its own, never the
//! window's: a program that holds a large copy can take seconds to hand it
//! over (4 MB from `xclip` took 4 s), and the window would stop for that
//! long. The window asks, and takes the answer when it has come. Each ask
//! has a number, so a screen can wait for what the clipboard held once a
//! session started, or once a computer's copy was put here.
//!
//! A large copy from a computer is claimed instead (`pace_clipboard`): a thread
//! of its own holds this device's clipboard for it, and it crosses when
//! something pastes. While that claim stands the clipboard is not read
//! here at all, since reading it would be a paste and fetch the content.

use pace_clipboard::{Claimer, Owner};
use pace_protocol::share::Clip;
use std::{
    sync::{Arc, OnceLock, mpsc},
    time::{Duration, Instant},
};

/// The thread that holds this device's clipboard for a claim, the same
/// for every screen open. `None` where the system gives no way to hold it
/// off the window's thread: a copy is then fetched at once.
fn owner() -> Option<&'static Arc<Owner>> {
    static OWNER: OnceLock<Option<Arc<Owner>>> = OnceLock::new();
    OWNER
        .get_or_init(|| {
            #[cfg(target_os = "linux")]
            let owner = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
                Owner::start(pace_clipboard::wlr::WlrClipboard::connect)
            } else {
                Owner::start(|| pace_clipboard::x11::X11Clipboard::connect(None))
            };
            #[cfg(windows)]
            let owner = Owner::start(pace_clipboard::windows::WinClipboard::open);
            #[cfg(target_os = "macos")]
            let owner = Owner::start(pace_clipboard::mac::ClaimBoard::open);
            owner.map(Arc::new)
        })
        .as_ref()
}

/// What a session claims through.
pub fn claimer() -> Option<Arc<dyn Claimer>> {
    owner().map(|o| o.clone() as Arc<dyn Claimer>)
}

/// Whether the clipboard holds a claim, and so is not to be read.
fn holds_claim() -> bool {
    owner().is_some_and(|o| o.holds())
}

/// How often the clipboard's text is read while a screen has the keyboard.
const TEXT_EVERY: Duration = Duration::from_millis(400);
/// How often its image is read while it holds no text.
const IMAGE_EVERY: Duration = Duration::from_secs(2);

/// The number of one ask of the clipboard's thread, in the order asked.
pub type Ask = u64;

enum Cmd {
    /// Reads it: the image too when `fresh`.
    Read { ask: Ask, fresh: bool },
    /// Puts a computer's copy on it, then reads it back.
    Apply { ask: Ask, clip: Clip },
    /// Clears it if it still holds the content with this digest.
    Clear { ask: Ask, digest: u64 },
}

/// What one ask came to.
struct Done {
    ask: Ask,
    /// What the clipboard holds now; `None` when this ask did not read it
    /// anew (the text was the same, and no image was due).
    now: Option<Option<(u64, Clip)>>,
    /// The digest a computer's copy has here, once put.
    from_host: Option<u64>,
}

/// This device's clipboard, as the window sees it: what it held when last
/// read, and the asks still on their way.
pub struct Clipboard {
    /// `None` where the system has no clipboard to open.
    cmds: Option<mpsc::Sender<Cmd>>,
    done: mpsc::Receiver<Done>,
    /// What it held when last read: its digest, and the content within
    /// the wire's limits.
    now: Option<(u64, Clip)>,
    /// The last ask made, and the last one answered.
    asked: Ask,
    answered: Ask,
    /// When a read was last asked for.
    read_asked: Instant,
    /// A read that brings the image too, until it is answered: what was
    /// read before it may be long out of date.
    fresh: Option<Ask>,
    /// The digest of the content last put here from a computer, to clear
    /// it when that computer's next copy does not come.
    from_host: Option<u64>,
}

impl Default for Clipboard {
    fn default() -> Self {
        let (cmds, queue) = mpsc::channel();
        let (answers, done) = mpsc::channel();
        let started = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || serve(&queue, &answers))
            .map_err(|e| tracing::warn!("no clipboard to share: {e}"))
            .is_ok();
        Self {
            cmds: started.then_some(cmds),
            done,
            now: None,
            asked: 0,
            answered: 0,
            read_asked: Instant::now(),
            fresh: None,
            from_host: None,
        }
    }
}

impl Clipboard {
    /// Takes the answers that have come.
    fn hear(&mut self) {
        loop {
            let done = match self.done.try_recv() {
                Ok(done) => done,
                Err(mpsc::TryRecvError::Empty) => break,
                // It could not open the clipboard, and said why.
                Err(mpsc::TryRecvError::Disconnected) => {
                    (self.cmds, self.fresh) = (None, None);
                    break;
                }
            };
            self.answered = done.ask;
            if let Some(now) = done.now {
                self.now = now;
            }
            if done.from_host.is_some() {
                self.from_host = done.from_host;
            }
            if self.fresh.is_some_and(|f| f <= done.ask) {
                self.fresh = None;
            }
        }
    }

    /// Hands `cmd` to the clipboard's thread. `None` when it is gone.
    fn ask(&mut self, cmd: impl FnOnce(Ask) -> Cmd) -> Option<Ask> {
        let ask = self.asked + 1;
        if self.cmds.as_ref()?.send(cmd(ask)).is_err() {
            self.cmds = None;
            return None;
        }
        self.asked = ask;
        Some(ask)
    }

    /// Asks for a read that brings the image too. A screen waits for its
    /// answer with [`Self::settled`].
    pub fn read_now(&mut self) -> Option<Ask> {
        self.hear();
        let ask = self.ask(|ask| Cmd::Read { ask, fresh: true })?;
        self.read_asked = Instant::now();
        self.fresh = Some(ask);
        Some(ask)
    }

    /// Once `ask` has been answered, the digest of what the clipboard held
    /// then (`None` inside when it held nothing a computer can take);
    /// `None` while it is still on its way.
    pub fn settled(&mut self, ask: Ask) -> Option<Option<u64>> {
        self.hear();
        (self.answered >= ask || self.cmds.is_none())
            .then(|| self.now.as_ref().map(|(digest, _)| *digest))
    }

    /// What the clipboard holds: the digest that tells one content from
    /// another, and the content. Asks for a new read when it is time to
    /// (`now` asks at once, and nothing is given until it is answered).
    /// `None` when it holds nothing a computer can take, or while a read
    /// that brings the image is on its way; a copy too large to go comes
    /// back empty with why (`Clip::withheld`).
    pub fn look(&mut self, now: bool) -> Option<&(u64, Clip)> {
        self.hear();
        if holds_claim() {
            return None;
        }
        if now {
            self.read_now();
        } else if self.answered == self.asked && self.read_asked.elapsed() >= TEXT_EVERY {
            // One read at a time: a slow one is not queued behind.
            self.read_asked = Instant::now();
            self.ask(|ask| Cmd::Read { ask, fresh: false });
        }
        if self.fresh.is_some() {
            return None;
        }
        self.now.as_ref()
    }

    /// Puts what a computer copied on this device's clipboard. Returns the
    /// ask to wait for with [`Self::settled`], whose digest is the copy's
    /// as it reads back here, for that computer's screen to remember: an
    /// image comes back encoded anew, so the digest of what was given
    /// would not match it, and the copy would be offered straight back to
    /// the computer it came from.
    pub fn apply(&mut self, clip: Clip) -> Option<Ask> {
        self.hear();
        let ask = self.ask(|ask| Cmd::Apply { ask, clip })?;
        self.fresh = Some(ask);
        Some(ask)
    }

    /// Clears this device's clipboard if it still holds what a computer
    /// gave last, never anything copied here since. Returns whether it
    /// does: the clipboard's thread looks once more before it clears.
    pub fn clear_from_host(&mut self) -> bool {
        self.hear();
        if holds_claim() {
            if let Some(owner) = owner() {
                owner.drop_claim();
            }
            return true;
        }
        let Some(given) = self.from_host else {
            return false;
        };
        if self.now.as_ref().map(|(digest, _)| *digest) != Some(given) {
            return false;
        }
        if self.ask(|ask| Cmd::Clear { ask, digest: given }).is_none() {
            return false;
        }
        (self.from_host, self.now) = (None, None);
        true
    }
}

/// The clipboard's thread: it opens the clipboard, and answers each ask
/// in turn until the window is gone.
fn serve(queue: &mpsc::Receiver<Cmd>, answers: &mpsc::Sender<Done>) {
    let Some(mut board) = Board::open() else {
        return;
    };
    let mut reader = Reader {
        text: None,
        image_read: Instant::now(),
    };
    while let Ok(cmd) = queue.recv() {
        let done = match cmd {
            // A claim was made since this was asked: reading would fetch
            // it.
            Cmd::Read { ask, .. } if holds_claim() => Done {
                ask,
                now: None,
                from_host: None,
            },
            Cmd::Read { ask, fresh } => Done {
                ask,
                now: reader.read(&mut board, fresh),
                from_host: None,
            },
            Cmd::Apply { ask, clip } => match board.set(&clip) {
                Ok(()) => {
                    let given = clip.digest();
                    let now = reader.read(&mut board, true).flatten();
                    let digest = now.as_ref().map_or(given, |(digest, _)| *digest);
                    Done {
                        ask,
                        now: Some(Some(now.unwrap_or((given, clip)))),
                        from_host: Some(digest),
                    }
                }
                Err(e) => {
                    tracing::warn!("cannot set this device's clipboard: {e}");
                    Done {
                        ask,
                        now: None,
                        from_host: None,
                    }
                }
            },
            Cmd::Clear { ask, digest } => {
                let now = reader.read(&mut board, true).flatten();
                if now.as_ref().map(|(d, _)| *d) == Some(digest) && board.clear() {
                    reader.text = None;
                    Done {
                        ask,
                        now: Some(None),
                        from_host: None,
                    }
                } else {
                    Done {
                        ask,
                        now: Some(now),
                        from_host: None,
                    }
                }
            }
        };
        if answers.send(done).is_err() {
            return;
        }
    }
}

/// What the clipboard's thread remembers between reads.
struct Reader {
    /// The text last seen, to tell a change without reading an image.
    text: Option<String>,
    image_read: Instant,
}

impl Reader {
    /// Reads the text, and the image when the text changed or went away
    /// (or `fresh`). `None` when the text was the same and no image was
    /// due: what was read last still stands.
    fn read(&mut self, board: &mut Board, fresh: bool) -> Option<Option<(u64, Clip)>> {
        let started = Instant::now();
        let text = board.text().filter(|t| !t.is_empty());
        let changed = text != self.text;
        let image_due = text.is_none() && self.image_read.elapsed() >= IMAGE_EVERY;
        if !(fresh || changed || image_due) {
            return None;
        }
        self.image_read = Instant::now();
        self.text = text.clone();
        let clip = Clip {
            text,
            png: board.png(),
            withheld: None,
        }
        .within_limits();
        tracing::debug!("read the clipboard in {} ms", started.elapsed().as_millis());
        Some(if clip.is_empty() && clip.withheld.is_none() {
            None
        } else {
            Some((clip.digest(), clip))
        })
    }
}

/// The clipboard itself, opened on its thread.
enum Board {
    System(arboard::Clipboard),
    /// A named pasteboard a test gave, never the person's.
    #[cfg(target_os = "macos")]
    Test(pace_clipboard::mac::TestPasteboard),
}

impl Board {
    fn open() -> Option<Self> {
        #[cfg(target_os = "macos")]
        if let Some(test) = pace_clipboard::mac::TestPasteboard::open() {
            return Some(Self::Test(test));
        }
        arboard::Clipboard::new()
            .map(Self::System)
            .map_err(|e| tracing::warn!("no clipboard to share: {e}"))
            .ok()
    }

    fn text(&mut self) -> Option<String> {
        match self {
            Self::System(board) => board.get_text().ok(),
            #[cfg(target_os = "macos")]
            Self::Test(board) => board.read().text,
        }
    }

    /// Its image, as PNG.
    fn png(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::System(board) => {
                let image = board.get_image().ok()?;
                let rgba = image::RgbaImage::from_raw(
                    image.width as u32,
                    image.height as u32,
                    image.bytes.into_owned(),
                )?;
                let mut png = Vec::new();
                image::DynamicImage::ImageRgba8(rgba)
                    .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                    .ok()?;
                Some(png)
            }
            #[cfg(target_os = "macos")]
            Self::Test(board) => board.read().png,
        }
    }

    fn set(&mut self, clip: &Clip) -> anyhow::Result<()> {
        let board = match self {
            Self::System(board) => board,
            #[cfg(target_os = "macos")]
            Self::Test(board) => return board.set(clip),
        };
        if let Some(png) = &clip.png {
            match image::load_from_memory_with_format(png, image::ImageFormat::Png) {
                Ok(image) => {
                    let rgba = image.to_rgba8();
                    board.set_image(arboard::ImageData {
                        width: rgba.width() as usize,
                        height: rgba.height() as usize,
                        bytes: rgba.into_raw().into(),
                    })?;
                }
                Err(e) => tracing::warn!("the image a computer copied could not be read: {e}"),
            }
        }
        // Most systems hold one kind at a time through this door: the
        // text when there is no image.
        if let (Some(text), None) = (&clip.text, &clip.png) {
            board.set_text(text.as_str())?;
        }
        Ok(())
    }

    fn clear(&mut self) -> bool {
        match self {
            Self::System(board) => board.clear().is_ok(),
            #[cfg(target_os = "macos")]
            Self::Test(board) => board.set(&Clip::default()).is_ok(),
        }
    }
}
