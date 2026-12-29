//! Last Pictures: the small picture each computer's card shows of what its
//! screen last looked like, one implementation for every app.
//!
//! The app has the decoded picture; this has the rules. While a session is
//! in front the app asks [`Session::picture_due`] about once a second, and
//! once more as the session leaves the front or ends; when the answer is
//! yes it takes the picture it shows, off its frame path, and hands it to
//! [`Session::keep_picture`]. Making it small and writing it happen here, on
//! a thread of their own.
//!
//! **What is never kept** ([`Gate`]): a guest's visit (the computer is
//! someone else's), an AI agent's session, a sign-in screen, a lock screen,
//! a permission prompt, a screen the computer could not read, anything
//! while a field that hides what is typed has the focus there, anything
//! while the computer's own monitors are blanked, and a picture that is
//! black. The computer says these things a moment after its screen
//! shows them, so a picture is taken only once all has been well for
//! [`SETTLED`], and is written only if all is still well [`SETTLED`]
//! later. A session that only ever shows the desktop and whose computer
//! cannot tell about its lock screen says nothing of it (docs/security.md,
//! "Last Pictures", names which).
//!
//! **Where**: one JPEG a computer, at most [`MOST_WIDE`] wide, beside the
//! fleet's files, readable by its owner alone, and out of a phone's
//! backups because that whole folder is. **What deletes them** is
//! `pace_cli::pictures`: the switch, leaving the fleet, being removed from
//! it, and removing the computer.

use crate::{ClientError, Device, HostScreen, Session, failed, net};
use image::{ExtendedColorType, ImageEncoder, codecs::jpeg::JpegEncoder};
use pace_cli::pictures::Pictures;
use pace_network::{Fingerprint, fleet::FleetDir, lock::Locked};
use std::{
    collections::{HashMap, VecDeque},
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, LazyLock, Mutex},
    time::{Duration, Instant, UNIX_EPOCH},
};

/// The widest a kept picture is, in pixels, and the tallest: a card's
/// picture is cut from it.
const MOST_WIDE: usize = 960;
const MOST_TALL: usize = 1200;
/// How a kept picture is compressed: a card shows it small.
const QUALITY: u8 = 78;
/// How often a session in front has its picture taken again.
const EVERY: Duration = Duration::from_secs(60);
/// How long all must have been well before a picture is taken, and how
/// long after before it is written.
const SETTLED: Duration = Duration::from_secs(2);
/// The brightest a channel of a black picture is, and how few of its
/// pixels may be brighter (a pointer, one in this many).
const BLACK: u8 = 24;
const BLACK_BUT_ONE_IN: usize = 4000;
/// The most pixels a picture handed over may have.
const MOST_PIXELS: usize = 64_000_000;
/// The longest [`Device::finish_last_pictures`] waits.
const FINISH_WITHIN: Duration = Duration::from_millis(1500);

/// A computer's last picture, for its card.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LastPicture {
    /// The JPEG's path. A newer one takes the same path.
    pub path: String,
    /// When it was written, in Unix milliseconds: a picture loaded for
    /// another time is stale.
    pub taken: u64,
}

/// When an app asks whether to take a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PictureMoment {
    /// The session is in front, on its screen: asked about once a second.
    InFront,
    /// It leaves the front, its app goes away, or it ends: asked once,
    /// before the picture is let go.
    Leaving,
}

/// Which way round a pixel's bytes are. The fourth is not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PixelOrder {
    Rgba,
    Bgra,
}

/// A picture as the app has it. Hand over a small one where the system
/// scales for nothing: it need only be 960 wide.
#[derive(Clone, uniffi::Enum)]
pub enum TakenPicture {
    /// Rows of four-byte pixels, `stride` bytes from one row to the next.
    Pixels {
        width: u32,
        height: u32,
        stride: u32,
        order: PixelOrder,
        pixels: Vec<u8>,
    },
    /// A JPEG the app made. It is read and made again, so what is kept is
    /// this size and holds nothing but the picture.
    Encoded { jpeg: Vec<u8> },
}

/// Why no picture is taken now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Never {
    /// A guest's visit, or an agent's session.
    NotOurs,
    /// No computer has answered yet.
    NotConnected,
    /// The sign-in screen, the lock screen or a permission prompt.
    NotTheDesktop,
    /// The computer sends black in place of a screen it can't read, or no
    /// picture at all.
    Unread,
    /// A field that hides what is typed has the focus.
    Secret,
    /// The computer's own monitors are blanked.
    Blanked,
    /// One of these was so a moment ago.
    JustNow,
}

/// What a session knows that decides whether its picture may be kept, as
/// the computer says it (`crate::net`).
#[derive(Debug, Default)]
pub(crate) struct Gate {
    /// A guest's or an agent's session.
    not_ours: bool,
    /// The computer that answered.
    host: Option<Fingerprint>,
    screen: Option<HostScreen>,
    unread: bool,
    secret: bool,
    /// Since when nothing of the above has changed.
    since: Option<Instant>,
    /// When a picture was last asked for.
    asked: Option<Instant>,
}

impl Gate {
    pub(crate) fn new(not_ours: bool) -> Self {
        Self {
            not_ours,
            ..Default::default()
        }
    }

    /// The computer answered, on a first connection or a new one: what it
    /// said on the last one no longer holds.
    pub(crate) fn connected(&mut self, host: Fingerprint, now: Instant) {
        *self = Self {
            not_ours: self.not_ours,
            host: Some(host),
            since: Some(now),
            asked: self.asked.or(Some(now)),
            ..Default::default()
        };
    }

    /// The computer says what its screen shows, and whether it reads it.
    pub(crate) fn showing(&mut self, screen: HostScreen, unread: bool, now: Instant) {
        (self.screen, self.unread) = (Some(screen), unread);
        self.since = Some(now);
    }

    /// The focus moved there: `secret` on a field that hides its text.
    pub(crate) fn focus(&mut self, secret: bool, now: Instant) {
        if self.secret != secret {
            self.secret = secret;
            self.since = Some(now);
        }
    }

    /// Why nothing is kept at `now`; `None` when a picture may be.
    /// `blanked` and `no_picture`: what the session's lists say now.
    pub(crate) fn refuses(&self, blanked: bool, no_picture: bool, now: Instant) -> Option<Never> {
        if self.not_ours {
            return Some(Never::NotOurs);
        }
        if self.host.is_none() {
            return Some(Never::NotConnected);
        }
        if self.screen.is_some_and(|s| s != HostScreen::Desktop) {
            return Some(Never::NotTheDesktop);
        }
        if self.unread || no_picture {
            return Some(Never::Unread);
        }
        if self.secret {
            return Some(Never::Secret);
        }
        if blanked {
            return Some(Never::Blanked);
        }
        self.since
            .is_none_or(|since| now.saturating_duration_since(since) < SETTLED)
            .then_some(Never::JustNow)
    }
}

/// Why the session behind `shared` keeps no picture now.
fn refuses(shared: &net::Shared) -> Option<Never> {
    let blanked = shared
        .monitors
        .locked()
        .list
        .as_ref()
        .is_some_and(|list| list.privacy_on());
    let no_picture = shared.no_picture.locked().is_some();
    shared
        .pictures
        .locked()
        .refuses(blanked, no_picture, Instant::now())
}

/// A picture on its way to being kept.
struct Job {
    host: Fingerprint,
    picture: TakenPicture,
    shared: Arc<net::Shared>,
    /// It may be written from here on, when all is still well.
    ripe: Instant,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Job>,
    working: bool,
    /// Someone waits for the queue to empty: nothing waits to settle.
    hurry: bool,
}

/// Hears when a computer's picture changed, on a thread of this library's.
#[uniffi::export(with_foreign)]
pub trait LastPicturesListener: Send + Sync {
    /// A picture was kept, or some were deleted: read them again
    /// (`Device::last_pictures`).
    fn last_pictures_changed(&self);
}

/// The pictures of one fleet folder, in this process.
pub(crate) struct Keeper {
    pictures: Pictures,
    fleet: FleetDir,
    queue: Mutex<Queue>,
    turned: Condvar,
    /// Held to write a picture and to delete them, with what each
    /// computer's last one was made of: nothing is written after it was
    /// deleted, and one like the last is not written again.
    kept: Mutex<HashMap<Fingerprint, u64>>,
    listener: Mutex<Option<Arc<dyn LastPicturesListener>>>,
}

static KEEPERS: LazyLock<Mutex<HashMap<PathBuf, Arc<Keeper>>>> = LazyLock::new(Default::default);

impl Keeper {
    /// The one keeper of the pictures beside `paths`' fleet, whoever asks:
    /// this device's pages and its sessions.
    pub(crate) fn of(paths: &pace_cli::Paths) -> Arc<Self> {
        KEEPERS
            .locked()
            .entry(paths.beside_fleet())
            .or_insert_with(|| {
                Arc::new(Self {
                    pictures: Pictures::of(paths),
                    fleet: paths.fleet.clone(),
                    queue: Mutex::default(),
                    turned: Condvar::new(),
                    kept: Mutex::default(),
                    listener: Mutex::default(),
                })
            })
            .clone()
    }

    fn changed(&self) {
        let listener = self.listener.locked().clone();
        if let Some(listener) = listener {
            listener.last_pictures_changed();
        }
    }

    /// Deletes every picture; none on its way is written after.
    pub(crate) fn clear(&self) -> io::Result<()> {
        self.forget(|pictures| pictures.clear())
    }

    fn set_on(&self, on: bool) -> io::Result<()> {
        self.forget(|pictures| pictures.set_on(on))
    }

    fn forget(&self, delete: impl FnOnce(&Pictures) -> io::Result<()>) -> io::Result<()> {
        self.queue.locked().waiting.clear();
        let done = {
            let mut kept = self.kept.locked();
            kept.clear();
            delete(&self.pictures)
        };
        self.changed();
        done
    }

    /// Deletes those of computers no longer in the fleet.
    pub(crate) fn sweep(&self, own: &[Fingerprint]) {
        let _writing = self.kept.locked();
        if let Err(e) = self.pictures.sweep(&self.fleet, own) {
            tracing::warn!("couldn't delete an old last picture: {e}");
        }
    }

    fn picture(&self, host: &Fingerprint) -> Option<LastPicture> {
        let path = self.pictures.path(host);
        let taken = fs::metadata(&path).and_then(|m| m.modified()).ok()?;
        Some(LastPicture {
            path: path.to_string_lossy().into_owned(),
            taken: taken
                .duration_since(UNIX_EPOCH)
                .map_or(0, |at| at.as_millis() as u64),
        })
    }

    /// Takes a picture on, in place of one of the same computer that still
    /// waits.
    fn take(self: &Arc<Self>, job: Job) {
        let mut queue = self.queue.locked();
        queue.waiting.retain(|waiting| waiting.host != job.host);
        queue.waiting.push_back(job);
        if !queue.working {
            let keeper = self.clone();
            queue.working = std::thread::Builder::new()
                .name("last-pictures".into())
                .spawn(move || keeper.work())
                .is_ok();
        }
    }

    /// Makes and writes what waits, then ends.
    fn work(&self) {
        // However it ends, the next picture starts another thread.
        struct Done<'a>(&'a Keeper);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.queue.locked().working = false;
                self.0.turned.notify_all();
            }
        }
        let _done = Done(self);
        loop {
            let Some(job) = self.queue.locked().waiting.pop_front() else {
                return;
            };
            if refuses(&job.shared).is_some() {
                continue;
            }
            let small = match small(&job.picture) {
                Ok(Some(small)) => small,
                Ok(None) => continue,
                Err(why) => {
                    tracing::debug!("a last picture was not made: {why}");
                    continue;
                }
            };
            self.settle(job.ripe);
            match self.write(&job.host, &small, || refuses(&job.shared).is_none()) {
                Ok(true) => self.changed(),
                Ok(false) => {}
                Err(e) => tracing::warn!("couldn't keep a last picture: {e}"),
            }
        }
    }

    /// Waits until `ripe`, or until someone waits for the queue.
    fn settle(&self, ripe: Instant) {
        let mut queue = self.queue.locked();
        while !queue.hurry {
            let left = ripe.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            queue = self
                .turned
                .wait_timeout(queue, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// Writes a computer's picture in place of its last one, unless it is
    /// the same, `well` says no, or it may not be there (the switch, the
    /// fleet's list). `false` when it wrote nothing.
    fn write(
        &self,
        host: &Fingerprint,
        small: &Small,
        well: impl FnOnce() -> bool,
    ) -> Result<bool, io::Error> {
        let mut kept = self.kept.locked();
        if !well() || !self.pictures.may_hold(&self.fleet, host) {
            return Ok(false);
        }
        let (path, made_of) = (self.pictures.path(host), small.made_of());
        if kept.get(host) == Some(&made_of) && path.exists() {
            return Ok(false);
        }
        let jpeg = small.jpeg()?;
        own_folder(&self.pictures.folder())?;
        let half = self.pictures.half_written(host);
        let written = own_file(&half, &jpeg).and_then(|()| fs::rename(&half, &path));
        if written.is_err() {
            let _ = fs::remove_file(&half);
        }
        written?;
        kept.insert(*host, made_of);
        Ok(true)
    }

    /// Waits until nothing is on its way, for as long as an app may take to
    /// go away.
    fn finish(&self) {
        let until = Instant::now() + FINISH_WITHIN;
        let mut queue = self.queue.locked();
        queue.hurry = true;
        self.turned.notify_all();
        while queue.working {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            queue = self
                .turned
                .wait_timeout(queue, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        queue.hurry = false;
    }
}

/// Makes a folder only its owner opens.
fn own_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
    folder.create(path)
}

/// Writes a new file only its owner reads. (On Windows both take the
/// permissions of the user's own data folder.)
fn own_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _ = fs::remove_file(path);
    let mut file = fs::OpenOptions::new();
    file.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    let mut file = file.open(path)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_data()
}

/// A picture made small: rows of RGB.
struct Small {
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl Small {
    fn black(&self) -> bool {
        let lit = self
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|p| p.iter().any(|&c| c > BLACK))
            .count();
        lit * BLACK_BUT_ONE_IN <= self.width * self.height
    }

    /// What tells it from another picture.
    fn made_of(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        (self.width, &self.rgb).hash(&mut hash);
        hash.finish()
    }

    fn jpeg(&self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, QUALITY)
            .write_image(
                &self.rgb,
                self.width as u32,
                self.height as u32,
                ExtendedColorType::Rgb8,
            )
            .map_err(io::Error::other)?;
        Ok(out)
    }
}

/// `picture` at the size it is kept; `None` for a black one.
fn small(picture: &TakenPicture) -> Result<Option<Small>, String> {
    let made = match picture {
        TakenPicture::Pixels {
            width,
            height,
            stride,
            order,
            pixels,
        } => {
            let swapped = *order == PixelOrder::Bgra;
            shrunk(
                (*width as usize, *height as usize),
                *stride as usize,
                4,
                swapped,
                pixels,
            )?
        }
        TakenPicture::Encoded { jpeg } => {
            let mut reader = image::ImageReader::with_format(
                io::Cursor::new(jpeg.as_slice()),
                image::ImageFormat::Jpeg,
            );
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(MOST_PIXELS as u64 * 4);
            reader.limits(limits);
            let rgb = reader.decode().map_err(|e| e.to_string())?.into_rgb8();
            let size = (rgb.width() as usize, rgb.height() as usize);
            shrunk(size, size.0 * 3, 3, false, &rgb)?
        }
    };
    Ok((!made.black()).then_some(made))
}

/// `pixels`, each `bytes` long, at the size a picture is kept: every pixel
/// the average of those it stands for.
fn shrunk(
    (width, height): (usize, usize),
    stride: usize,
    bytes: usize,
    swapped: bool,
    pixels: &[u8],
) -> Result<Small, String> {
    let whole = height
        .checked_sub(1)
        .and_then(|above| above.checked_mul(stride))
        .and_then(|above| above.checked_add(width.checked_mul(bytes)?));
    if width == 0
        || width.checked_mul(height).is_none_or(|n| n > MOST_PIXELS)
        || stride < width * bytes
        || whole.is_none_or(|whole| pixels.len() < whole)
    {
        return Err(format!("{width} by {height} is no picture"));
    }
    let scale = (MOST_WIDE as f64 / width as f64)
        .min(MOST_TALL as f64 / height as f64)
        .min(1.0);
    let of = |side: usize| ((side as f64 * scale).round() as usize).max(1);
    let (w, h) = (of(width), of(height));
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let (top, bottom) = (y * height / h, ((y + 1) * height).div_ceil(h));
        for x in 0..w {
            let (left, right) = (x * width / w, ((x + 1) * width).div_ceil(w));
            let mut sum = [0u64; 3];
            for row in top..bottom {
                let at = row * stride;
                for pixel in pixels[at + left * bytes..at + right * bytes].chunks_exact(bytes) {
                    for (sum, &c) in sum.iter_mut().zip(pixel) {
                        *sum += u64::from(c);
                    }
                }
            }
            if swapped {
                sum.swap(0, 2);
            }
            let count = ((bottom - top) * (right - left)) as u64;
            rgb.extend(sum.map(|c| ((c + count / 2) / count) as u8));
        }
    }
    Ok(Small {
        width: w,
        height: h,
        rgb,
    })
}

#[uniffi::export]
impl Session {
    /// Whether to take this session's picture now: its rules let one be
    /// kept (the module's documentation has them), and in front, a minute
    /// has gone since the last. Cheap enough to ask every second, never in
    /// the frame path. After a yes, take the picture shown, whole and
    /// without anything of the app's drawn over it, and hand it to
    /// `keep_picture`.
    pub fn picture_due(&self, moment: PictureMoment) -> bool {
        let Some(keeper) = &self.pictures else {
            return false;
        };
        let lately = || {
            let asked = self.shared.pictures.locked().asked;
            asked.is_none_or(|at| at.elapsed() < EVERY)
        };
        // Out of sight it gets no video: what the app holds is old.
        if moment == PictureMoment::InFront && (self.shared.unseen() || lately()) {
            return false;
        }
        if refuses(&self.shared).is_some() || !keeper.pictures.on() {
            return false;
        }
        self.shared.pictures.locked().asked = Some(Instant::now());
        true
    }

    /// Keeps this as the computer's last picture, if its rules still let
    /// it. Returns at once: it is made small and written on a thread of
    /// this library's.
    pub fn keep_picture(&self, picture: TakenPicture) {
        let Some(keeper) = &self.pictures else {
            return;
        };
        let Some(host) = self.shared.pictures.locked().host else {
            return;
        };
        keeper.take(Job {
            host,
            picture,
            shared: self.shared.clone(),
            ripe: Instant::now() + SETTLED,
        });
    }
}

impl Session {
    /// `Device::finish_last_pictures`, for a program that has the session
    /// and no device: the viewer's window, as it closes.
    pub fn finish_last_pictures(&self) {
        if let Some(keeper) = &self.pictures {
            keeper.finish();
        }
    }
}

#[uniffi::export]
impl Device {
    /// Each computer's last picture, by its name in the fleet; a computer
    /// that has none is drawn by its kind. Deletes those of computers no
    /// longer in the fleet. Read them again when the listener says so.
    pub fn last_pictures(&self) -> HashMap<String, LastPicture> {
        let keeper = self.pictures();
        keeper.sweep(&self.own_keys());
        let Ok(Some(fleet)) = self.fleet_dir().load() else {
            return HashMap::new();
        };
        fleet
            .roster
            .members
            .iter()
            .filter_map(|m| Some((m.name.clone(), keeper.picture(&m.host?)?)))
            .collect()
    }

    /// Whether Keep Last Pictures is on: it is until the person turns it
    /// off. Kept on this device beside the pictures, for every program of
    /// this device's, and not in the app's own settings.
    pub fn keeps_last_pictures(&self) -> bool {
        self.pictures().pictures.on()
    }

    /// Turns Keep Last Pictures on or off. Off deletes them all at once;
    /// an error says that some could not be, and none is kept from then on
    /// either way.
    pub fn set_keeps_last_pictures(&self, on: bool) -> Result<(), ClientError> {
        self.pictures().set_on(on).map_err(|e| {
            failed(if on {
                format!("Couldn't turn on Keep Last Pictures: {e}.")
            } else {
                format!("Couldn't delete every last picture: {e}. Try again.")
            })
        })
    }

    /// Who hears that a picture changed: one listener, the last given.
    pub fn watch_last_pictures(&self, listener: Arc<dyn LastPicturesListener>) {
        *self.pictures().listener.locked() = Some(listener);
    }

    /// Waits until the pictures on their way are written, at most a second
    /// and a half: called as the app quits or the system puts it away,
    /// after `Session::keep_picture`.
    pub fn finish_last_pictures(&self) {
        self.pictures().finish();
    }
}

impl Device {
    pub(crate) fn pictures(&self) -> Arc<Keeper> {
        Keeper::of(&self.paths())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pace_network::{Identity, fleet::Role};

    fn key() -> Fingerprint {
        Identity::generate().unwrap().fingerprint()
    }

    /// A session of the person's own with `host`, whose computer said
    /// nothing against keeping its picture for a while.
    fn well(host: Fingerprint) -> net::Shared {
        let shared = net::Shared::default();
        shared
            .pictures
            .locked()
            .connected(host, Instant::now() - SETTLED);
        shared
    }

    fn picture(lit: u8) -> TakenPicture {
        TakenPicture::Pixels {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            order: PixelOrder::Bgra,
            pixels: [lit, 0, 0, 255].repeat(1920 * 1080),
        }
    }

    /// What a session may never leave a picture of, and that each stops it
    /// for a while after it is over: the computer says so only after its
    /// screen changed.
    #[test]
    fn what_is_never_kept() {
        let (host, now) = (key(), Instant::now());
        let settled = now - SETTLED;
        let ours = || {
            let mut gate = Gate::new(false);
            gate.connected(host, settled);
            gate
        };
        assert_eq!(ours().refuses(false, false, now), None);
        // Before any computer answered.
        assert_eq!(
            Gate::new(false).refuses(false, false, now),
            Some(Never::NotConnected)
        );
        // A guest's visit, and an agent's session, on any screen.
        let mut visit = Gate::new(true);
        visit.connected(host, settled);
        assert_eq!(visit.refuses(false, false, now), Some(Never::NotOurs));
        // The sign-in screen, the lock screen, a permission prompt; then
        // the desktop again, not at once.
        for screen in [HostScreen::SignIn, HostScreen::Locked, HostScreen::Prompt] {
            let mut gate = ours();
            gate.showing(screen, false, settled);
            assert_eq!(gate.refuses(false, false, now), Some(Never::NotTheDesktop));
            gate.showing(HostScreen::Desktop, false, now);
            assert_eq!(gate.refuses(false, false, now), Some(Never::JustNow));
            assert_eq!(gate.refuses(false, false, now + SETTLED), None);
        }
        // Black in place of a screen the computer can't read, or nothing.
        let mut gate = ours();
        gate.showing(HostScreen::Desktop, true, settled);
        assert_eq!(gate.refuses(false, false, now), Some(Never::Unread));
        assert_eq!(ours().refuses(false, true, now), Some(Never::Unread));
        // A field that hides what is typed.
        let mut gate = ours();
        gate.focus(true, settled);
        assert_eq!(gate.refuses(false, false, now), Some(Never::Secret));
        gate.focus(false, now);
        assert_eq!(gate.refuses(false, false, now), Some(Never::JustNow));
        // The privacy screen.
        assert_eq!(ours().refuses(true, false, now), Some(Never::Blanked));
        // A new connection knows nothing of what the last one was told.
        let mut gate = ours();
        gate.connected(host, now);
        assert_eq!(gate.refuses(false, false, now), Some(Never::JustNow));
    }

    /// Black is no picture; anything else is kept small.
    #[test]
    fn a_black_picture_is_none() {
        assert!(small(&picture(BLACK)).unwrap().is_none());
        let kept = small(&picture(200)).unwrap().unwrap();
        assert_eq!((kept.width, kept.height), (960, 540));
        assert_eq!(kept.rgb[..3], [0, 0, 200]);
        // Fewer bytes than it says it has.
        let short = TakenPicture::Pixels {
            width: 64,
            height: 64,
            stride: 256,
            order: PixelOrder::Rgba,
            pixels: vec![9; 256 * 63],
        };
        assert!(small(&short).is_err());
    }

    /// What deletes the pictures, and that none is written after: the
    /// switch, removing the computer, leaving the fleet, being removed.
    #[test]
    fn what_deletes_them() {
        let dir = std::env::temp_dir().join(format!("pace-pictures-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let device = Device::open(dir.to_string_lossy().into_owned()).unwrap();
        device.set_root_store(Arc::new(crate::manage::tests::Fixed(Mutex::new(None))));
        let paths = device.paths();
        pace_cli::init_at(&paths, Some("phone".into()), None).unwrap();
        let (studio, laptop) = (key(), key());
        let add = |name: &'static str, host| {
            pace_cli::resign(&paths, "add a computer", |roster| {
                Ok(roster.enroll(name, Role::Host, host, None, 0)?)
            })
            .unwrap();
        };
        add("studio", studio);
        add("laptop", laptop);
        let keeper = device.pictures();
        let lit = small(&picture(200)).unwrap().unwrap();
        let keep = |host| keeper.write(&host, &lit, || true).unwrap();
        let names = || {
            let mut names: Vec<_> = device.last_pictures().into_keys().collect();
            names.sort();
            names
        };

        // Kept, for its owner alone, and not written again unchanged.
        assert!(keep(studio) && keep(laptop) && !keep(studio));
        assert_eq!(names(), ["laptop", "studio"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&keeper.pictures.folder()), 0o700);
            assert_eq!(mode(&keeper.pictures.path(&studio)), 0o600);
        }
        // A computer the fleet has not.
        assert!(!keep(key()));
        // What the session says between taking it and writing it counts.
        let shared = well(studio);
        assert_eq!(refuses(&shared), None);
        shared
            .pictures
            .locked()
            .showing(HostScreen::Locked, false, Instant::now());
        let other = small(&picture(100)).unwrap().unwrap();
        let wrote = keeper.write(&studio, &other, || refuses(&shared).is_none());
        assert!(!wrote.unwrap());

        // Removed with its computer.
        pace_cli::remove(&paths, "laptop").unwrap();
        assert!(!keeper.pictures.path(&laptop).exists() && !keep(laptop));
        assert_eq!(names(), ["studio"]);

        // The switch: at once, and none after, until it is on again. One
        // that can't be read keeps none.
        device.set_keeps_last_pictures(false).unwrap();
        assert!(!keeper.pictures.folder().exists() && !keep(studio));
        device.set_keeps_last_pictures(true).unwrap();
        assert!(keep(studio));
        fs::write(dir.join("last-pictures.json"), b"{").unwrap();
        assert!(!device.keeps_last_pictures() && names().is_empty());
        assert!(!keeper.pictures.folder().exists());
        device.set_keeps_last_pictures(true).unwrap();

        // Leaving, which keeps the switch as it was.
        assert!(keep(studio));
        device.leave_fleet().unwrap();
        assert!(!keeper.pictures.folder().exists() && !keep(studio));
        assert!(device.keeps_last_pictures());

        // Taken out of the fleet it is in: its list still has the computer.
        pace_cli::init_at(&paths, Some("phone".into()), None).unwrap();
        add("studio", studio);
        assert!(keep(studio));
        pace_cli::resign(&paths, "remove this phone", |roster| {
            roster.remove("phone");
            Ok(())
        })
        .unwrap();
        assert!(device.removal().is_some());
        assert!(!keeper.pictures.folder().exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
