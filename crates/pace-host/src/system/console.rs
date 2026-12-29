//! The computer's own screen as the monitor shows it, whoever is drawing
//! on it: the display manager's login screen, a locked desktop, a
//! signed-in one. The service reads it from the framebuffers the keeper
//! hands over ([`super::keeper`], [`super::kms`]), so it needs nothing
//! from any desktop and asks no desktop's permission, which a login
//! screen could not give.
//!
//! One monitor, or every monitor as one picture (All Monitors): each lit
//! screen has a framebuffer of its own, turned upright where the desktop
//! turned the monitor, and put at the monitor's place on the grid of
//! pixels the viewer is told of ([`super::arrange`]), in a
//! [`crate::composite::Composite`], scaled down to fit the encoders and
//! the viewer's screen as every other host's picture of them all is.
//!
//! On a GPU the screens are drawn into the picture there
//! ([`super::gpu`]): turned, scaled to the size sent and composed on the
//! GPU, and read in place by an encoder on it (NVENC), so a framebuffer
//! never comes to system memory; an encoder that cannot is handed the
//! composed picture read back. Where the GPU cannot (a virtual machine's
//! display, a driver whose framebuffers it will not take), each is read
//! on the CPU ([`super::kms`]) as before.
//!
//! A framebuffer says nothing about what changed, so each screen is read
//! only when it flipped to another framebuffer (each at its own refresh
//! rate) or is due a comparison: on the GPU, a flip is a change where the
//! screen is drawn, and a comparison is made there a tile at a time; on
//! the CPU its rows are compared with the last picture of it as they are
//! copied. Only what differs is handed to the encoder.

use super::{
    arrange::Laid,
    drm::{Kind, Plane, Screen},
    gpu::{Compositor, TestScreen},
    guarded::Stalled,
    keeper::Keeper,
    kms::Reader,
    policy::Console,
    remote::RemoteCapture,
    seat,
};
use crate::{
    composite::{self, Composite},
    encode::{Link, Rect, dmabuf},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, PointerWatcher, ScreenCapture, Shown},
};
use anyhow::Context;
use pace_protocol::{control::Control, monitor::Area};
use std::{
    os::fd::OwnedFd,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use super::console_failure as failure;

/// The screen stopped being one to show while a session was looking at
/// it (it became another account's, or the keeper went away): the
/// session's keyboard and pointer are taken away before anything else,
/// with whatever the viewer was holding down ([`super::typing::let_go`]).
fn lost(why: impl Into<String>) -> anyhow::Error {
    super::typing::let_go();
    failure(why)
}

/// How often the screen is looked at for a flip to another framebuffer
/// while a session waits for a change.
const LOOK: Duration = Duration::from_millis(3);
/// How often its pixels are compared when it has not flipped: a program
/// that draws straight onto the screen (a text console, a boot splash)
/// never flips.
const COMPARE: Duration = Duration::from_millis(100);

/// Where the service last put the pointer, in the shown screen's pixels,
/// packed as two 32-bit halves; `i64::MIN` before it has. The pointer's
/// image has no hot spot of its own on real hardware: it is learned from
/// this and where the image is drawn while both stand still
/// ([`super::hot_spot`]).
static PLACED: AtomicI64 = AtomicI64::new(i64::MIN);

/// Notes where the pointer was put.
pub fn pointer_placed(x: i32, y: i32) {
    PLACED.store(((x as i64) << 32) | (y as u32 as i64), Ordering::Relaxed);
}

fn placed() -> Option<(i32, i32)> {
    match PLACED.load(Ordering::Relaxed) {
        i64::MIN => None,
        v => Some(((v >> 32) as i32, v as u32 as i32)),
    }
}

/// The screens as a viewer is told of them, where the desktop put them
/// as far as that is known ([`super::arrange`]).
pub fn monitors_of(screens: &[Screen]) -> Vec<Monitor> {
    let laid = super::arrange::lay_out(screens);
    *MADE.lock().unwrap_or_else(|e| e.into_inner()) = laid
        .iter()
        .filter(|l| l.made)
        .map(|l| l.monitor.id.clone())
        .collect();
    laid.into_iter().map(|laid| laid.monitor).collect()
}

/// The screens the desktop made for a viewer that the console's list last
/// held: in the desktop's list, with no kernel connector behind them. The
/// owner's helper makes them, so this process's own list of made screens
/// (`crate::display::made`) never has them.
static MADE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Whether the monitor `id` is a screen the desktop made for a viewer, as
/// the console last listed it.
pub fn is_made(id: &str) -> bool {
    MADE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|m| m == id)
}

/// The computer's own monitors as a picture of the console names them,
/// read without opening one: the lit screens the keeper reads from the
/// kernel, where the desktop put them (the owner's helper, or the sign-in
/// screen's settings, as for a picture), and no screen made for a viewer.
/// For choosing a guest's screen while nobody has the computer open
/// (`crate::guests`). Nothing is shown, woken or captured.
pub fn list_monitors() -> anyhow::Result<Vec<Monitor>> {
    let service = super::service().context("this process is not the system service")?;
    let mut keeper = Keeper::connect(&service.places).context("the keeper can't be reached")?;
    let arranging = super::arrange::Watching::start();
    let (screens, _) = keeper.screens(false)?;
    anyhow::ensure!(
        !screens.is_empty(),
        "no monitor of this computer is lit just now"
    );
    arranging.read_once(Duration::from_secs(2));
    Ok(monitors_of(&screens)
        .into_iter()
        .filter(|m| !is_made(&m.id))
        .collect())
}

/// The lit screens and their framebuffers. A display that went dark for
/// want of input is woken first, as a person would by moving the mouse.
fn lit(source: &mut Source) -> anyhow::Result<(Vec<Screen>, Vec<OwnedFd>)> {
    let ask = |source: &mut Source| source.screens(true).map_err(|e| failure(format!("{e:#}")));
    let found = ask(source)?;
    if !found.0.is_empty() {
        return Ok(found);
    }
    if let Source::Keeper(keeper) = source
        && let Err(e) = super::typing::nudge(keeper)
    {
        tracing::warn!("the display is dark and could not be woken: {e:#}");
    }
    let until = Instant::now() + Duration::from_secs(6);
    loop {
        if !ask(source)?.0.is_empty() {
            // Lit, and still black until who has it draws again.
            std::thread::sleep(crate::awake::REPAINT);
            let found = ask(source)?;
            if !found.0.is_empty() {
                return Ok(found);
            }
        }
        if Instant::now() >= until {
            return Err(failure(
                "no screen of this computer is lit, and moving its mouse did not wake one: \
                 there is nothing to share. `sudo pace doctor console` on it says what the \
                 system service can read",
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn picture(screen: &Screen) -> Option<&Plane> {
    screen.planes.iter().find(|p| p.kind == Kind::Picture)
}

/// Whether a screen in the picture is to be read again: it flipped to
/// another framebuffer since it was read, or is due a comparison.
fn due(drawn: &Drawn, screens: &[Screen], pointer: bool) -> bool {
    let screen = screens.iter().find(|s| s.name == drawn.name);
    let fb = screen.and_then(picture).map_or(0, |p| p.fb.id);
    let moved = pointer && screen.and_then(pointer_key) != drawn.pointer;
    fb != drawn.last_fb || moved || drawn.compared.elapsed() >= COMPARE
}

/// Where a screen's pointer plane is drawn in its upright picture, when it
/// shows one there: its framebuffer, the part of it shown, and the
/// rectangle it covers in the picture of `screen` turned `turn` quarter
/// turns clockwise (the primary plane's pixels), cut to the screen.
struct PointerPlace<'a> {
    plane: &'a Plane,
    src: (u32, u32, u32, u32),
    upright: (u32, u32, u32, u32),
}

fn pointer_place(screen: &Screen, turn: u8) -> Option<PointerPlace<'_>> {
    let shown = picture(screen)?;
    let plane = screen.planes.iter().find(|p| p.kind == Kind::Pointer)?;
    if plane.width == 0 || plane.height == 0 || plane.src.2 == 0 || plane.src.3 == 0 {
        return None;
    }
    // Cut to the screen, in its own pixels, with the framebuffer's part
    // cut alike.
    let (sw, sh) = (screen.width as i64, screen.height as i64);
    let (px, py) = (plane.x as i64, plane.y as i64);
    let (pw, ph) = (plane.width as i64, plane.height as i64);
    let (x0, y0) = (px.max(0), py.max(0));
    let (x1, y1) = ((px + pw).min(sw), (py + ph).min(sh));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let scale = |v: i64, of: i64, by: u32| (v * by as i64 / of) as u32;
    let src = (
        plane.src.0 + scale(x0 - px, pw, plane.src.2),
        plane.src.1 + scale(y0 - py, ph, plane.src.3),
        scale(x1 - x0, pw, plane.src.2).max(1),
        scale(y1 - y0, ph, plane.src.3).max(1),
    );
    // The screen's pixels as the primary plane's, which the picture is
    // made of, then turned upright.
    let (fw, fh) = (shown.src.2 as i64, shown.src.3 as i64);
    let to = |v: i64, of: i64, by: i64| v * by / of.max(1);
    let (ax, ay) = (to(x0, sw, fw), to(y0, sh, fh));
    let (aw, ah) = (to(x1, sw, fw) - ax, to(y1, sh, fh) - ay);
    if aw <= 0 || ah <= 0 {
        return None;
    }
    let (ux, uy, uw, uh) = super::arrange::turned_rect(
        turn,
        (shown.src.2, shown.src.3),
        (ax as i32, ay as i32, aw as u32, ah as u32),
    );
    Some(PointerPlace {
        plane,
        src,
        upright: (ux.max(0) as u32, uy.max(0) as u32, uw, uh),
    })
}

/// What tells one look at a screen's pointer from the next: its
/// framebuffer and where it is.
fn pointer_key(screen: &Screen) -> Option<(u32, i32, i32)> {
    screen
        .planes
        .iter()
        .find(|p| p.kind == Kind::Pointer)
        .map(|p| (p.fb.id, p.x, p.y))
}

/// The pointer's image read on the processor, upright: blended over the
/// rows of a screen as they are handed to the picture.
#[derive(Default)]
struct CpuPointer {
    /// Where it is in the upright screen: x, y, width, height.
    at: (u32, u32, u32, u32),
    /// Its pixels, BGRA with the color multiplied by alpha, as the plane
    /// holds them.
    pixels: Vec<u8>,
    raw: Vec<u8>,
    /// A row with the pointer blended in.
    row: Vec<u8>,
}

impl CpuPointer {
    /// Row `y` of the upright screen to hand on: `row` itself, or a copy
    /// with the pointer blended over it.
    fn over<'a>(&'a mut self, y: u32, row: &'a [u8]) -> &'a [u8] {
        let (x0, y0, w, h) = self.at;
        if self.pixels.is_empty() || y < y0 || y >= y0 + h {
            return row;
        }
        self.row.clear();
        self.row.extend_from_slice(row);
        let from = ((y - y0) * w) as usize * 4;
        let over = &self.pixels[from..from + w as usize * 4];
        let start = x0 as usize * 4;
        let Some(under) = self.row.get_mut(start..) else {
            return &self.row;
        };
        for (d, s) in under
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(over.as_chunks::<4>().0)
        {
            let keep = 255 - s[3] as u32;
            for c in 0..3 {
                d[c] = (s[c] as u32 + (d[c] as u32 * keep + 127) / 255).min(255) as u8;
            }
        }
        &self.row
    }
}

/// Row `y` of a picture of `size` (four bytes a pixel, in `raw`) once
/// turned `cw` quarter turns clockwise, into `out`, which holds as many
/// pixels as the turned picture is wide (or fewer).
fn turn_row(raw: &[u8], size: (u32, u32), cw: u8, y: u32, out: &mut [u8]) {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let y = y as usize;
    for (x, px) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        // The pixel of the unturned picture that lands at (x, y).
        let (sx, sy) = match cw % 4 {
            1 => (y, h - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            3 => (w - 1 - y, x),
            _ => (x, y),
        };
        let at = (sy * w + sx) * 4;
        px.copy_from_slice(&raw[at..at + 4]);
    }
}

/// Where the screens come from: the keeper, which reads them from the
/// kernel, or the bench's stand-in on this computer's GPU.
enum Source {
    Keeper(Keeper),
    Test(TestScreen),
}

impl Source {
    /// The lit screens, with their framebuffers' files when `files`.
    fn screens(&mut self, files: bool) -> anyhow::Result<(Vec<Screen>, Vec<OwnedFd>)> {
        match self {
            Self::Keeper(keeper) => keeper.screens(files),
            Self::Test(test) => test.now(files),
        }
    }
}

/// One screen drawn into the picture.
struct Drawn {
    /// The connector, as the kernel names it.
    name: String,
    /// The quarter turns clockwise that make its framebuffer upright
    /// (`arrange::upright`).
    turn: u8,
    /// The framebuffer last read, and when its pixels were last compared.
    last_fb: u32,
    compared: Instant,
    /// Its pointer plane as last drawn into the picture, while the picture
    /// carries the pointer.
    pointer: Option<(u32, i32, i32)>,
}

/// Hands `raw`, a framebuffer of `size` read as it is (four bytes a
/// pixel), to source `i` of `composite` turned upright `turn` quarter turns
/// clockwise, a row at a time through `row`.
fn take_turned(
    composite: &mut Composite,
    i: usize,
    raw: &[u8],
    size: (u32, u32),
    turn: u8,
    row: &mut Vec<u8>,
    pointer: &mut CpuPointer,
) {
    let (width, height) = super::arrange::turned_size(turn, size);
    row.resize(width as usize * 4, 0);
    for y in 0..height {
        turn_row(raw, size, turn, y, row);
        composite.take_row(i, y, pointer.over(y, row));
    }
}

/// The stand-in screen `$PACE_TEST_CONSOLE` asks for ("2560x1440@120"): a
/// whole session then shows it as the system service shows a monitor
/// ([`ConsoleCapture::test`]), on the GPU, its size following the network
/// and the viewers. Only for a stand-in host.
pub fn test_screen() -> Option<((u32, u32), u32)> {
    let asked = std::env::var("PACE_TEST_CONSOLE").ok()?;
    if !pace_network::standin::only() {
        return None;
    }
    let (size, fps) = asked.split_once('@').unwrap_or((&asked, "60"));
    let (w, h) = size.split_once('x')?;
    Some((
        (w.parse().ok()?, h.parse().ok()?),
        fps.parse::<u32>().ok()?.clamp(1, 360),
    ))
}

/// The format of that screen: what most desktops scan out.
pub const TEST_FORMAT: u32 = u32::from_le_bytes(*b"XR24");

pub struct ConsoleCapture {
    /// The account the service was installed for: whose desktop this may
    /// show ([`super::policy`]). `None` for the bench's stand-in, which is
    /// nobody's.
    owner: Option<u32>,
    source: Source,
    reader: Reader,
    /// The screens drawn on the GPU, when it can ([`super::gpu`]); read on
    /// the CPU by `reader` otherwise.
    gpu: Option<Compositor>,
    /// Why the GPU does not draw them, said once.
    no_gpu: Option<String>,
    /// The GPU failed to draw them in this capture: it is not tried
    /// again until the next.
    gpu_failed: bool,
    /// The GPU's picture, for an encoder that reads it in place, and
    /// whether the one open does.
    slot: Arc<dmabuf::Slot>,
    direct: bool,
    /// What the GPU drew since it was last handed on, and what changed in
    /// its picture since the last grab, for an encoder reading it in place.
    drew: Option<Rect>,
    pending: Option<Rect>,
    /// How long the last look that read a screen took, from asking for its
    /// framebuffers to handing the picture on (`pace doctor bench`).
    read_took: Option<Duration>,
    screens: Vec<Screen>,
    /// What the viewer asked for.
    wanted: Option<Shown>,
    /// Whether the picture is every monitor; otherwise it is `drawn`'s
    /// one.
    all: bool,
    /// The screens read into the picture, in the composite's order.
    drawn: Vec<Drawn>,
    /// Where the picture is among the computer's screens, and where each
    /// monitor in it is, for input.
    area: DesktopArea,
    pieces: Vec<Piece>,
    /// The picture: `drawn`'s screens, then, in All Monitors, any screen
    /// the desktop made for a viewer, which the kernel does not show and
    /// which stays black.
    composite: Composite,
    /// The most the picture of every monitor is sent at (the viewer's
    /// screen, or less for the network).
    limit: Option<(u32, u32)>,
    /// A turned framebuffer read as it is, and one of its rows turned.
    raw: Vec<u8>,
    row: Vec<u8>,
    /// Whether the picture carries the pointer (`draw_pointer`), and its
    /// image as the processor blends it in.
    pointer: bool,
    cpu_pointer: CpuPointer,
    resized: bool,
    epoch: u32,
    /// What the console shows, since when, whether a picture of it has
    /// been read, and whether a dark display was woken for it.
    console: Console,
    since: Instant,
    pictured: bool,
    woken: bool,
    /// Keeps the monitors' arrangement read while this is open, and the
    /// count of its changes this last laid out.
    _arranging: super::arrange::Watching,
    arranged: u32,
    /// The viewer's screen and how a made screen joins the desktop, for
    /// the owner's desktop when it takes over to make one.
    viewer: Option<crate::platform::ViewerScreen>,
    join: (Option<pace_protocol::monitor::Join>, bool, bool),
    /// Why the owner's desktop could not make one, when it was asked.
    no_owner: Option<String>,
}

/// How long after the console changed hands (a desktop to its lock
/// screen) a picture is taken to be of the new screen, not the old one.
const SETTLED: Duration = Duration::from_millis(300);

impl ConsoleCapture {
    pub fn open() -> anyhow::Result<Self> {
        let opened = Self::open_now();
        super::note_screen(match &opened {
            Ok(capture) => Ok(capture.describe()),
            Err(e) => Err(format!("{e:#}")),
        });
        opened
    }

    fn open_now() -> anyhow::Result<Self> {
        let service = super::service().context("this process is not the system service")?;
        let owner = service.marker.owner_uid;
        // Whose screen it is decides whether it is shown at all.
        let console = seat::console(owner);
        console.for_viewer().map_err(failure)?;
        let keeper = Keeper::connect(&service.places).map_err(|e| failure(format!("{e:#}")))?;
        Self::from_source(Some(owner), Source::Keeper(keeper), console)
    }

    /// The bench's stand-in (`pace doctor bench --console-test`): a screen
    /// painted on this computer's GPU, `size` of `fourcc` at `fps`, read
    /// as the service reads the console's, and nobody's.
    pub fn test(size: (u32, u32), fourcc: u32, fps: u32) -> anyhow::Result<Self> {
        let card = std::fs::read_dir("/dev/dri")?
            .flatten()
            .map(|e| e.path().to_string_lossy().into_owned())
            .filter(|p| p.rsplit('/').next().is_some_and(|n| n.starts_with("card")))
            .find(|p| super::kms::render_node(p).is_some())
            .context("this computer has no GPU with a render node")?;
        let test = TestScreen::open(&card, size.0, size.1, fourcc, fps)?;
        Self::from_source(None, Source::Test(test), Console::Desktop)
    }

    fn from_source(
        owner: Option<u32>,
        mut source: Source,
        console: Console,
    ) -> anyhow::Result<Self> {
        let arranging = super::arrange::Watching::start();
        let (screens, files) = lit(&mut source)?;
        // The desktop's arrangement, read before the viewer is told of the
        // monitors, so the first list it hears is already the desk's.
        if owner.is_some() {
            arranging.read_once(Duration::from_secs(2));
        }
        let mut capture = Self {
            owner,
            source,
            reader: Reader::default(),
            gpu: None,
            no_gpu: None,
            gpu_failed: false,
            slot: Arc::new(dmabuf::Slot::default()),
            direct: false,
            drew: None,
            pending: None,
            read_took: None,
            screens: Vec::new(),
            wanted: None,
            all: false,
            drawn: Vec::new(),
            viewer: None,
            join: (None, false, false),
            no_owner: None,
            area: DesktopArea {
                left: 0,
                top: 0,
                width: 0,
                height: 0,
            },
            pieces: Vec::new(),
            composite: Composite::new(&[], true),
            limit: None,
            raw: Vec::new(),
            row: Vec::new(),
            pointer: false,
            cpu_pointer: CpuPointer::default(),
            resized: false,
            epoch: 0,
            console,
            since: Instant::now(),
            pictured: false,
            woken: false,
            _arranging: arranging,
            arranged: super::arrange::changes(),
        };
        capture.use_gpu(&screens);
        capture.lay_out(screens);
        capture.read_all(&files)?;
        Ok(capture)
    }

    /// Opens the GPU to draw `screens` on, when it may: every screen on
    /// one card that is a GPU's, not a plain display chip's.
    fn use_gpu(&mut self, screens: &[Screen]) {
        let Some(first) = screens.first() else {
            return;
        };
        let card = first.card.clone();
        if self.gpu_failed || self.gpu.as_ref().is_some_and(|g| g.card() == card) {
            return;
        }
        self.gpu = None;
        let why = if screens.iter().any(|s| s.card != card) {
            Some("its monitors are on more than one graphics card".to_owned())
        } else if !super::gpu::wanted(super::kms::plain_driver(&first.driver)) {
            None
        } else {
            match Compositor::open(&card) {
                Ok(gpu) => {
                    self.gpu = Some(gpu);
                    None
                }
                Err(e) => {
                    // A GPU that does not answer is one the owner should
                    // hear of: the screens are read without it, slower.
                    if e.is::<Stalled>() {
                        tracing::warn!("the GPU did not open in time: {e:#}");
                    }
                    Some(format!("{e:#}"))
                }
            }
        };
        match (&self.gpu, why) {
            (Some(_), _) => {
                self.no_gpu = None;
                // Nothing is kept on the CPU of a screen the GPU draws.
                self.composite = Composite::new(&[], false);
                self.composite.fit_one(true);
            }
            (None, why) => {
                if let Some(why) = &why
                    && self.no_gpu.as_ref() != Some(why)
                {
                    tracing::info!(
                        "the console's framebuffers are read on the CPU, not drawn on the GPU: {why}"
                    );
                }
                self.no_gpu = why;
            }
        }
    }

    /// The GPU could not draw the screens: they are read on the CPU from
    /// here on, and the picture starts again at the size that gives.
    fn leave_gpu(&mut self, why: &anyhow::Error) {
        tracing::warn!(
            "the GPU could not draw the console's framebuffers ({why:#}): reading them on the \
             CPU instead"
        );
        self.gpu = None;
        self.gpu_failed = true;
        self.no_gpu = Some(format!("{why:#}"));
        self.slot.clear();
        self.direct = false;
        self.drew = None;
        self.pending = None;
        self.composite = Composite::new(&[], true);
        self.resized = true;
    }

    /// What the viewer is shown of `laid`, the lit screens as the desktop
    /// arranged them: the index of the one monitor (the one asked for,
    /// else the desktop's main one), or `None` for every one.
    fn choose(&self, laid: &[Laid]) -> Option<usize> {
        let lit = self.screens.len().min(laid.len());
        let main = || {
            laid[..lit]
                .iter()
                .position(|l| l.monitor.primary)
                .unwrap_or(0)
        };
        match &self.wanted {
            Some(Shown::All) if lit > 1 => None,
            Some(Shown::Monitor(id)) => Some(
                self.screens
                    .iter()
                    .position(|s| &s.name == id)
                    .unwrap_or_else(main),
            ),
            _ => Some(main()),
        }
    }

    /// Takes a new list of screens: what is shown of them, where, and at
    /// what size.
    fn lay_out(&mut self, screens: Vec<Screen>) {
        if screens.is_empty() {
            return;
        }
        self.screens = screens;
        let laid = super::arrange::lay_out(&self.screens);
        let one = self.choose(&laid);
        self.all = one.is_none();
        // One monitor, or every one: the lit screens first, then any the
        // desktop made for a viewer, whose place stays black.
        let picked: Vec<&Laid> = match one {
            Some(i) => laid.get(i).into_iter().collect(),
            None => laid.iter().collect(),
        };
        let now = Instant::now();
        let screens = &self.screens;
        let lit = |l: &Laid| screens.iter().find(|s| s.name == l.monitor.id);
        self.drawn = picked
            .iter()
            .filter_map(|l| {
                lit(l).map(|s| Drawn {
                    name: s.name.clone(),
                    // Upright: a monitor the desktop turned is shown as it
                    // stands, and a pointer's place on it is counted the
                    // same way.
                    turn: l.turn,
                    last_fb: 0,
                    compared: now,
                    pointer: None,
                })
            })
            .collect();
        // Each known by its CRTC, so a monitor that stays keeps its picture
        // while the others change.
        let sources: Vec<(u64, Area)> = picked
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let key = lit(l).map_or(u64::MAX - i as u64, |s| s.crtc as u64);
                (key, l.monitor.area())
            })
            .collect();
        self.composite.set_sources(&sources);
        self.composite.layout(one.map(|_| 0), self.limit);
        // The GPU's picture, at the size sent, in a layout an encoder on
        // it (NVENC) reads where it is.
        if let Some(gpu) = self.gpu.as_mut() {
            let wanted = crate::encode::dmabuf_modifiers(dmabuf::ARGB8888);
            if let Err(e) = gpu.canvas(self.composite.width(), self.composite.height(), &wanted) {
                self.leave_gpu(&e);
                let screens = std::mem::take(&mut self.screens);
                return self.lay_out(screens);
            }
            self.slot.clear();
            self.drew = None;
            self.pending = None;
        }
        self.area = DesktopArea::of(self.composite.desktop());
        self.pieces = picked
            .iter()
            .map(|l| Piece::whole(DesktopArea::of(l.monitor.area())))
            .collect();
    }

    /// Whether `screens` is another set of screens, or another size, than
    /// the one laid out.
    fn differs(&self, screens: &[Screen]) -> bool {
        let shape = |s: &Screen| {
            let (w, h) = picture(s).map_or((s.width, s.height), |p| (p.src.2, p.src.3));
            (s.name.clone(), w, h)
        };
        screens.len() != self.screens.len()
            || screens
                .iter()
                .zip(&self.screens)
                .any(|(a, b)| shape(a) != shape(b))
    }

    /// Reads screen `i` of the picture into it, noting what changed: on
    /// the GPU, all of it when it flipped, else what differs when
    /// `compare` asks.
    fn read(&mut self, i: usize, files: &[OwnedFd], compare: bool) -> anyhow::Result<()> {
        let Some(drawn) = self.drawn.get_mut(i) else {
            return Ok(());
        };
        let Some(screen) = self.screens.iter().find(|s| s.name == drawn.name) else {
            return Ok(());
        };
        let Some(plane) = picture(screen) else {
            return Ok(());
        };
        let (turn, src) = (drawn.turn, plane.src);
        // The pointer, where the picture carries it: drawn over the screen
        // as it is read, so a pointer that moved is a screen compared again.
        let pointer = self.pointer.then(|| pointer_place(screen, turn)).flatten();
        let pointer_key = self.pointer.then(|| pointer_key(screen)).flatten();
        if let Some(gpu) = self.gpu.as_mut() {
            let Some(dst) = self.composite.placed(i) else {
                return Ok(());
            };
            // A screen that flipped changed all over; one that did not is
            // compared, as it is drawn, with what it showed.
            let compare = compare && drawn.last_fb == plane.fb.id;
            let (uw, uh) = super::arrange::turned_size(turn, (src.2, src.3));
            let over = pointer.and_then(|p| {
                // The upright screen's pixels as the canvas holds them.
                let (x, y, w, h) = p.upright;
                let sx = |v: u32| (v as u64 * dst.width as u64 / uw.max(1) as u64) as u32;
                let sy = |v: u32| (v as u64 * dst.height as u64 / uh.max(1) as u64) as u32;
                let (x0, y0) = (sx(x), sy(y));
                let (x1, y1) = (sx(x + w).min(dst.width), sy(y + h).min(dst.height));
                (x1 > x0 && y1 > y0).then(|| super::gpu::Over {
                    fb: &p.plane.fb,
                    src: p.src,
                    dst: Rect {
                        x: dst.x + x0,
                        y: dst.y + y0,
                        width: x1 - x0,
                        height: y1 - y0,
                    },
                })
            });
            let changed = gpu.draw(screen, &plane.fb, files, src, dst, turn, compare, over)?;
            (drawn.last_fb, drawn.compared) = (plane.fb.id, Instant::now());
            drawn.pointer = pointer_key;
            if let Some(r) = changed {
                self.drew = Some(self.drew.map_or(r, |d| d.union(r)));
            }
            return Ok(());
        }
        // The pointer's image, read and turned upright first.
        let cpu = &mut self.cpu_pointer;
        cpu.pixels.clear();
        if let Some(p) = &pointer {
            let (w, h) = (p.src.2, p.src.3);
            cpu.raw.clear();
            let raw = &mut cpu.raw;
            let read = self
                .reader
                .rows(screen, &p.plane.fb, files, p.src, |_, row| {
                    raw.extend_from_slice(&row[..w as usize * 4])
                });
            // A pointer with no alpha of its own covers what is under it.
            if p.plane.fb.format == super::kms::XRGB8888 {
                for px in raw.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
            }
            if read.is_ok() && p.upright.2 * p.upright.3 == w * h {
                let (uw, uh) = (p.upright.2, p.upright.3);
                cpu.pixels.resize(uw as usize * uh as usize * 4, 0);
                for y in 0..uh {
                    let at = (y * uw) as usize * 4;
                    turn_row(
                        &cpu.raw,
                        (w, h),
                        turn,
                        y,
                        &mut cpu.pixels[at..at + uw as usize * 4],
                    );
                }
                cpu.at = p.upright;
            } else if let Err(e) = read {
                tracing::debug!("the pointer's image could not be read: {e:#}");
            }
        }
        let composite = &mut self.composite;
        let read = if turn == 0 {
            self.reader.rows(screen, &plane.fb, files, src, |y, row| {
                composite.take_row(i, y, cpu.over(y, row))
            })
        } else {
            // Read as it is, then turned upright a row at a time.
            let size = (src.2, src.3);
            let raw_stride = size.0 as usize * 4;
            self.raw.resize(raw_stride * size.1 as usize, 0);
            let raw = &mut self.raw;
            let read = self.reader.rows(screen, &plane.fb, files, src, |y, row| {
                let at = y as usize * raw_stride;
                raw[at..at + raw_stride].copy_from_slice(row);
            });
            if read.is_ok() {
                take_turned(composite, i, &self.raw, size, turn, &mut self.row, cpu);
            }
            read
        };
        read.map_err(|e| failure(format!("{e:#}")))?;
        (drawn.last_fb, drawn.compared) = (plane.fb.id, Instant::now());
        drawn.pointer = pointer_key;
        self.composite.took(i);
        Ok(())
    }

    /// Reads every screen in the picture, whole.
    fn read_all(&mut self, files: &[OwnedFd]) -> anyhow::Result<()> {
        for i in 0..self.drawn.len() {
            if let Err(e) = self.read(i, files, false) {
                if self.gpu.is_none() {
                    return Err(e);
                }
                // Read again on the CPU, laid out for it. The picture is
                // another size now: `resized` stays, so an encoder open on
                // the old one is opened again.
                self.leave_gpu(&e);
                let screens = std::mem::take(&mut self.screens);
                self.lay_out(screens);
                return self.read_all(files);
            }
        }
        self.hand_on()
    }

    /// Hands on what the GPU drew: to the encoder that reads its picture in
    /// place, once the GPU has drawn it, and read back into the picture
    /// for one that does not.
    fn hand_on(&mut self) -> anyhow::Result<()> {
        let (Some(gpu), Some(r)) = (self.gpu.as_mut(), self.drew.take()) else {
            return Ok(());
        };
        let done = if self.direct {
            gpu.finish()
        } else {
            self.composite
                .fill(r, |frame, start, stride| gpu.read(r, frame, start, stride))
        };
        if let Err(e) = done {
            self.leave_gpu(&e);
            return Ok(());
        }
        if let Some(buffer) = gpu.buffer() {
            self.slot.publish(buffer, r);
        }
        if self.direct {
            self.pending = Some(self.pending.map_or(r, |p| p.union(r)));
        }
        Ok(())
    }

    /// Looks at the screens once: reads each that flipped (or is due a
    /// comparison), and notes a change of size or of screens.
    fn look(&mut self) -> anyhow::Result<()> {
        // The screen may have become another account's since the last
        // look: it is shown no longer, and the viewer is told why.
        let console = self.owner.map_or(Console::Desktop, seat::console);
        console.for_viewer().map_err(lost)?;
        if console != self.console {
            self.console = console;
            self.since = Instant::now();
            self.pictured = false;
            self.woken = false;
        }
        // The keeper asks the kernel whose screen this is at every
        // request, so this is where a screen that became another
        // account's is first seen.
        let (screens, _) = self
            .source
            .screens(false)
            .map_err(|e| lost(format!("{e:#}")))?;
        // A display that went dark keeps its last picture until the
        // viewer's own mouse or keyboard wakes it. Unless that picture is
        // of the screen before this one (GNOME turns the display off as
        // it locks): then it is woken once, so that the viewer sees the
        // lock screen and not the desktop it hides.
        if screens.is_empty() {
            if !self.pictured
                && !self.woken
                && let Source::Keeper(keeper) = &mut self.source
            {
                self.woken = true;
                if let Err(e) = super::typing::nudge(keeper) {
                    tracing::debug!("the display went dark and could not be woken: {e:#}");
                }
            }
            return Ok(());
        }
        // The monitors moved, or who is drawing them arranges them
        // differently: the viewer and the pointer are told at the next
        // layout.
        let arranged = super::arrange::changes();
        if self.differs(&screens) || arranged != self.arranged {
            self.arranged = arranged;
            self.resized = true;
            self.epoch = self.epoch.wrapping_add(1);
            return Ok(());
        }
        if !self.drawn.iter().any(|d| due(d, &screens, self.pointer)) {
            return Ok(());
        }
        let reading = Instant::now();
        let (screens, files) = self
            .source
            .screens(true)
            .map_err(|e| lost(format!("{e:#}")))?;
        if screens.is_empty() {
            return Ok(());
        }
        if self.differs(&screens) {
            self.resized = true;
            self.epoch = self.epoch.wrapping_add(1);
            return Ok(());
        }
        self.screens = screens;
        // Only the screens that flipped, each at its own refresh rate.
        for i in 0..self.drawn.len() {
            if due(&self.drawn[i], &self.screens, self.pointer)
                && let Err(e) = self.read(i, &files, true)
            {
                if self.gpu.is_none() {
                    return Err(e);
                }
                self.leave_gpu(&e);
                return Ok(());
            }
        }
        self.hand_on()?;
        self.read_took = Some(reading.elapsed());
        // An encoder could not read the GPU's picture in place: it is read
        // back from now on, and the encoder opens again (as at a new size)
        // to be handed pixels.
        if self.direct && self.slot.refused() {
            self.direct = false;
            self.pending = None;
            self.resized = true;
        }
        if self.since.elapsed() >= SETTLED {
            self.pictured = true;
        }
        Ok(())
    }

    /// How long the last look that read a screen took.
    pub fn read_took(&self) -> Option<Duration> {
        self.read_took
    }

    pub fn how(&self) -> String {
        match (&self.gpu, self.reader.how) {
            (Some(_), _) if self.direct => {
                "drawn on the GPU, which the encoder reads in place".to_owned()
            }
            (Some(_), _) => "drawn on the GPU, then read back".to_owned(),
            (None, Some(super::kms::How::Driver)) => "read by its graphics driver".to_owned(),
            (None, _) => "mapped".to_owned(),
        }
    }
}

/// Why a screen cannot be added or the monitors blanked from the sign-in
/// or lock screen, where nobody's desktop is there to do it.
const NOT_SIGNED_IN: &str = "a screen can't be added while Pace Remote runs at the sign-in screen";

/// Why the monitors cannot be turned off for One Screen there.
const MONITORS_NOT_SIGNED_IN: &str =
    "its monitors can't be changed while Pace Remote runs at the sign-in or lock screen";

impl ConsoleCapture {
    /// Whether the owner's desktop can do what the console cannot: make a
    /// screen, and blank the monitors.
    fn through_owner(&self) -> pace_protocol::monitor::Offer {
        use pace_protocol::monitor::Offer;
        if let Some(why) = &self.no_owner {
            return Offer::No(why.clone());
        }
        let Some(owner) = self.owner else {
            return Offer::No(NOT_SIGNED_IN.to_owned());
        };
        if seat::console(owner) == Console::Desktop && super::remote::helper_connected() {
            Offer::Yes
        } else {
            Offer::No(NOT_SIGNED_IN.to_owned())
        }
    }

    /// Whether the owner's own desktop is what the computer shows now, with
    /// their helper there to change it.
    fn owner_signed_in(&self) -> bool {
        self.owner
            .is_some_and(|owner| seat::console(owner) == Console::Desktop)
            && super::remote::helper_connected()
    }

    /// The owner's desktop, to take over from this console: told the
    /// viewer's screen and how a made screen joins.
    pub fn owner_desktop(&mut self) -> anyhow::Result<OwnerDesktop> {
        use pace_protocol::monitor::Offer;
        if let Offer::No(why) = self.through_owner() {
            anyhow::bail!(why);
        }
        let opened = super::remote::Target::owner()
            .map_err(anyhow::Error::from)
            .and_then(|target| RemoteCapture::open(&target))
            .and_then(|mut inner| {
                if let Some(viewer) = self.viewer {
                    inner.set_viewer(viewer)?;
                }
                if let Some(limit) = self.limit {
                    inner.fit_within(limit)?;
                }
                inner.set_join(self.join.0, self.join.1, self.join.2);
                inner.draw_pointer(self.pointer);
                Ok(OwnerDesktop::new(self.owner.unwrap_or_default(), inner))
            });
        if let Err(e) = &opened {
            self.no_owner = Some(format!("{e:#}"));
        }
        opened
    }
}

impl ScreenCapture for ConsoleCapture {
    fn for_screen(_: &crate::platform::Screen) -> anyhow::Result<Self> {
        Self::open()
    }

    fn describe(&self) -> String {
        let shown = match self.drawn.first() {
            _ if self.all => "every monitor".to_owned(),
            Some(one) => one.name.clone(),
            None => "nothing".to_owned(),
        };
        format!("the console's framebuffers ({shown}, {})", self.how())
    }

    fn width(&self) -> u32 {
        self.composite.width()
    }

    fn height(&self) -> u32 {
        self.composite.height()
    }

    fn area(&self) -> DesktopArea {
        self.area
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        loop {
            self.look()?;
            // Read in place, the GPU's picture is what changes; read back,
            // the picture here.
            let changed = if self.direct {
                self.pending.is_some()
            } else {
                self.composite.changed()
            };
            if changed || self.resized {
                return Ok(true);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            std::thread::sleep(left.min(LOOK));
        }
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        // Whatever is on the screens now, compared or not.
        let (screens, files) = self
            .source
            .screens(true)
            .map_err(|e| failure(format!("{e:#}")))?;
        if screens.is_empty() {
            // Dark: the picture it last showed.
        } else if self.differs(&screens) {
            self.resized = true;
            self.epoch = self.epoch.wrapping_add(1);
        } else {
            self.screens = screens;
            self.read_all(&files)?;
        }
        if self.direct {
            self.pending = None;
            return Ok(Grab {
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: self.composite.width(),
                    height: self.composite.height(),
                },
                pixels: &[],
                stride: 0,
            });
        }
        Ok(self.composite.grab_all())
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        if self.direct {
            return Ok(self.pending.take().map(|rect| Grab {
                rect,
                pixels: &[],
                stride: 0,
            }));
        }
        Ok(self.composite.grab_changed())
    }

    /// The GPU's picture, for an encoder on that GPU to read where it is,
    /// when the screens are drawn there in a layout it imports.
    fn link(&mut self) -> Link {
        match &self.gpu {
            Some(gpu) if gpu.buffer().is_some() && !self.slot.refused() => Link::Dmabuf {
                slot: self.slot.clone(),
                beside: false,
            },
            _ => Link::None,
        }
    }

    /// An encoder that reads the GPU's picture is handed no pixels; one
    /// that cannot is handed it read back, starting with the whole of it.
    fn set_direct(&mut self, direct: bool) -> anyhow::Result<()> {
        let direct = direct && self.gpu.is_some();
        if direct != self.direct {
            self.direct = direct;
            self.pending = None;
            if self.gpu.is_some() {
                // The picture as it stands, whole, for the one starting.
                self.drew = Some(Rect {
                    x: 0,
                    y: 0,
                    width: self.composite.width(),
                    height: self.composite.height(),
                });
                self.hand_on()?;
            }
        }
        Ok(())
    }

    fn resized(&self) -> bool {
        self.resized
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        let (screens, files) = lit(&mut self.source)?;
        self.use_gpu(&screens);
        self.lay_out(screens);
        self.read_all(&files)?;
        self.resized = false;
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        let monitors = monitors_of(&self.screens);
        // Every lit monitor as one picture, sent smaller when it is larger
        // than the encoders or the viewer's screen take, as the menu says.
        let all = self.screens.len() > 1;
        let all_size = all
            .then(|| {
                let d = Area::bounding(monitors.iter().map(Monitor::area));
                let sent = composite::all_size((d.width, d.height), self.limit);
                (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1])
            })
            .flatten();
        Monitors {
            one_screen: Some(pace_protocol::monitor::OneScreen {
                on: false,
                sized: false,
                sized_note: None,
                can: match self.through_owner() {
                    pace_protocol::monitor::Offer::No(_) if !self.owner_signed_in() => {
                        pace_protocol::monitor::Offer::No(MONITORS_NOT_SIGNED_IN.to_owned())
                    }
                    other => other,
                },
                failed: None,
            }),
            monitors,
            shown: match self.drawn.first() {
                _ if self.all => Shown::All,
                Some(one) => Shown::Monitor(one.name.clone()),
                None => Shown::All,
            },
            all,
            chosen_on_host: false,
            all_size,
            added: None,
            join: None,
            fitted: Some(self.through_owner()),
            privacy: Some(pace_protocol::monitor::Privacy {
                on: false,
                can: self.through_owner(),
            }),
            withheld: None,
            only_screen: false,
        }
    }

    fn pieces(&self) -> Vec<Piece> {
        self.pieces.clone()
    }

    /// Fits every monitor as one picture within `limit`, from the next
    /// `resize`. One monitor is sent as it is, and the encoder scales it.
    /// On the GPU, the picture is scaled there, one monitor or every one,
    /// from now on.
    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        let d = self.composite.desktop();
        if self.all {
            composite::all_size((d.width, d.height), Some(limit))
        } else if self.gpu.is_some() {
            // Drawn at the size sent, one screen alone too.
            crate::platform::fit_within((d.width, d.height), limit)
        } else {
            (self.width(), self.height())
        }
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        if self.gpu.is_some() {
            if self.limit != Some(limit) {
                self.limit = Some(limit);
                self.epoch = self.epoch.wrapping_add(1);
                self.resize()?;
            }
            return Ok(self.gpu.is_some());
        }
        if self.limit != Some(limit) {
            self.limit = Some(limit);
            // The size the menu says every monitor is sent at may change.
            self.epoch = self.epoch.wrapping_add(1);
            let d = self.composite.desktop();
            if self.all
                && composite::all_size((d.width, d.height), self.limit)
                    != (self.composite.width(), self.composite.height())
            {
                self.resized = true;
            }
        }
        Ok(false)
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        self.viewer = Some(viewer);
        Ok(false)
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        self.join = (how.or(self.join.0), soft, private);
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        if on != self.pointer {
            self.pointer = on;
            // Each screen is drawn again whole, with the pointer or without.
            for drawn in &mut self.drawn {
                drawn.last_fb = 0;
                drawn.pointer = None;
            }
        }
        on
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        self.wanted = Some(wanted.clone());
        if self.screens.is_empty() {
            return Ok(false);
        }
        let laid = super::arrange::lay_out(&self.screens);
        let changes = match self.choose(&laid) {
            None => !self.all,
            Some(i) => {
                self.all
                    || self.drawn.first().map(|d| &d.name) != self.screens.get(i).map(|s| &s.name)
            }
        };
        if changes {
            self.resized = true;
            self.epoch = self.epoch.wrapping_add(1);
        }
        Ok(changes)
    }
}

/// The owner's desktop read through their helper, for a computer whose
/// console the service cannot read itself (a driver that does not show its
/// framebuffers). Only ever the owner's own unlocked desktop: the moment
/// the screen is anything else, this ends, since the desktop's way of
/// sharing knows nothing of who is at the seat.
pub struct OwnerDesktop {
    owner: u32,
    inner: RemoteCapture,
}

/// The pointer while the picture is the owner's desktop through their
/// helper: where it is and its shape come from the helper's picture
/// ([`helper_pointer`]), not from the pointer plane, which knows nothing of
/// a screen the desktop made for a viewer and draws the pointer at each
/// monitor's own scale. `Some` while that picture is shown, holding a new
/// shape until the pointer's watcher sends it.
static OWNER_POINTER: std::sync::Mutex<Option<Option<Control>>> = std::sync::Mutex::new(None);

fn owner_pointer() -> std::sync::MutexGuard<'static, Option<Option<Control>>> {
    OWNER_POINTER.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the owner's helper said of the pointer in its picture, with a new
/// shape's RGBA rows in `rgba`. Its word is the owner's: every number is
/// checked first.
pub fn helper_pointer(news: crate::windows::wire::HelperPointer, rgba: &[u8]) {
    let mut held = owner_pointer();
    let Some(shape) = held.as_mut() else {
        return;
    };
    if let Some((x, y)) = news.at
        && x.is_finite()
        && y.is_finite()
    {
        crate::platform::told::say(Some(crate::platform::PointerAt::Picture(x, y)));
    }
    if let Some((width, height, hot_x, hot_y)) = news.shape {
        let side = pace_protocol::control::MAX_CURSOR_SIDE;
        let fits = (1..=side).contains(&width)
            && (1..=side).contains(&height)
            && hot_x < width
            && hot_y < height
            && rgba.len() == width as usize * height as usize * 4;
        if fits {
            *shape = Some(Control::Cursor {
                width,
                height,
                hot_x,
                hot_y,
                rgba: rgba.to_vec(),
            });
        }
    }
}

impl OwnerDesktop {
    fn new(owner: u32, inner: RemoteCapture) -> Self {
        // Nothing is said of the pointer until the helper says it.
        *owner_pointer() = Some(None);
        crate::platform::told::say(None);
        Self { owner, inner }
    }

    /// Opens it in place of a console that failed with `why`, when the
    /// owner's desktop is what the computer is showing and their helper
    /// is there. `None` when it is not, and `why` stands.
    pub fn instead_of(why: &anyhow::Error) -> Option<anyhow::Result<Self>> {
        let service = super::service()?;
        let owner = service.marker.owner_uid;
        if seat::console(owner) != Console::Desktop || !super::remote::helper_connected() {
            return None;
        }
        tracing::warn!("the console cannot be read ({why:#}): showing the owner's desktop");
        let opened = super::remote::Target::owner()
            .map_err(anyhow::Error::from)
            .and_then(|target| RemoteCapture::open(&target))
            .map(|inner| Self::new(owner, inner));
        super::note_screen(match &opened {
            Ok(capture) => Ok(capture.describe()),
            Err(e) => Err(format!("{e:#}")),
        });
        Some(opened)
    }

    /// Says where in its picture the screen made for a viewer is, for the
    /// pointer (`arrange::owner_made`): the whole picture while it shows
    /// that screen alone, its place among every monitor while it shows
    /// them all with it.
    fn note_made(&self) {
        let monitors = self.inner.monitors();
        super::arrange::owner_made(match monitors.shown {
            Shown::Fitted => Some(self.inner.area()),
            Shown::All => monitors.added.map(DesktopArea::of),
            Shown::Monitor(_) => None,
        });
    }

    /// Whether the screen is still the owner's unlocked desktop.
    fn still_theirs(&self) -> anyhow::Result<()> {
        match seat::console(self.owner) {
            Console::Desktop => Ok(()),
            now => Err(lost(format!(
                "this computer is showing {} now, and its graphics driver does not let the \
                 system service read that screen: it shows the desktop again once its owner \
                 is back on it",
                now.words()
            ))),
        }
    }
}

impl ScreenCapture for OwnerDesktop {
    fn for_screen(_: &crate::platform::Screen) -> anyhow::Result<Self> {
        anyhow::bail!("the owner's desktop is opened in place of a console that failed")
    }

    fn describe(&self) -> String {
        self.inner.describe()
    }

    fn width(&self) -> u32 {
        self.inner.width()
    }

    fn height(&self) -> u32 {
        self.inner.height()
    }

    fn area(&self) -> DesktopArea {
        self.inner.area()
    }

    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        self.still_theirs()?;
        self.inner.wait_for_change(deadline)
    }

    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        self.still_theirs()?;
        self.inner.grab_all()
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        self.still_theirs()?;
        self.inner.grab_changed()
    }

    fn resized(&self) -> bool {
        self.inner.resized()
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        self.still_theirs()?;
        self.inner.resize()?;
        self.note_made();
        Ok(())
    }

    fn monitors(&self) -> Monitors {
        self.inner.monitors()
    }

    fn pieces(&self) -> Vec<Piece> {
        self.inner.pieces()
    }

    fn sized_for(&self, limit: (u32, u32)) -> (u32, u32) {
        self.inner.sized_for(limit)
    }

    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        self.still_theirs()?;
        let scaled = self.inner.fit_within(limit)?;
        self.note_made();
        Ok(scaled)
    }

    fn monitors_epoch(&self) -> u32 {
        self.inner.monitors_epoch()
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        self.inner.show(wanted)
    }

    fn set_viewer(&mut self, viewer: crate::platform::ViewerScreen) -> anyhow::Result<bool> {
        self.inner.set_viewer(viewer)
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        self.inner.draw_pointer(on)
    }

    fn set_privacy(&mut self, on: bool) {
        self.inner.set_privacy(on);
        self.note_made();
    }

    fn set_one_screen(&mut self, want: Option<crate::display::one::Want>) {
        self.inner.set_one_screen(want);
        self.note_made();
    }

    fn someone_here(&mut self) -> bool {
        self.inner.someone_here()
    }

    fn set_join(&mut self, how: Option<pace_protocol::monitor::Join>, soft: bool, private: bool) {
        self.inner.set_join(how, soft, private);
        self.note_made();
    }
}

impl Drop for OwnerDesktop {
    fn drop(&mut self) {
        super::arrange::owner_made(None);
        *owner_pointer() = None;
        crate::platform::told::say(None);
    }
}

/// The hot spots learned for the pointer's images, kept for the life of
/// the service so a shape seen in one session is known in the next.
static HOT_SPOTS: std::sync::LazyLock<std::sync::Mutex<super::hot_spot::HotSpots>> =
    std::sync::LazyLock::new(Default::default);

/// The pointer's image, read from the screen's pointer plane.
pub struct ConsolePointer {
    owner: u32,
    keeper: Keeper,
    reader: Reader,
}

impl ConsolePointer {
    pub fn open() -> anyhow::Result<Self> {
        let service = super::service().context("this process is not the system service")?;
        Ok(Self {
            owner: service.marker.owner_uid,
            keeper: Keeper::connect(&service.places)?,
            reader: Reader::default(),
        })
    }

    /// The pointer's image on any screen that draws one, as the wire
    /// carries it.
    fn image(&mut self) -> anyhow::Result<Option<(u32, Control)>> {
        let (screens, files) = self.keeper.screens(true)?;
        let laid = super::arrange::lay_out(&screens);
        for (screen, laid) in screens.iter().zip(&laid) {
            let monitor = &laid.monitor;
            let Some(plane) = screen.planes.iter().find(|p| p.kind == Kind::Pointer) else {
                continue;
            };
            let (w, h) = (plane.src.2.min(256), plane.src.3.min(256));
            if w == 0 || h == 0 {
                continue;
            }
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            self.reader.rows(
                screen,
                &plane.fb,
                &files,
                (plane.src.0, plane.src.1, w, h),
                |_, row| {
                    // The plane's color is multiplied by its alpha; the
                    // wire carries it straight.
                    for px in row.as_chunks::<4>().0 {
                        let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
                        let straight = |c: u8| match a {
                            0 => 0,
                            255 => c,
                            a => ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8,
                        };
                        rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
                    }
                },
            )?;
            // A monitor the desktop turned has its pointer drawn turned
            // too, where the turned picture has it: both are turned
            // upright, as the picture is.
            let turn = laid.turn;
            let (plane_x, plane_y, w, h) = super::arrange::turned_rect(
                turn,
                (screen.width, screen.height),
                (plane.x, plane.y, w, h),
            );
            if turn != 0 {
                let unturned = std::mem::take(&mut rgba);
                let size = super::arrange::turned_size(turn, (w, h));
                let mut row = vec![0u8; w as usize * 4];
                for y in 0..h {
                    turn_row(&unturned, size, turn, y, &mut row);
                    rgba.extend_from_slice(&row);
                }
            }
            // Where the image sits relative to the pointer: the driver
            // says so in a virtual machine; on real hardware it is learned
            // per image while the pointer stands still, and the top left
            // until then.
            let hot = match plane.hotspot {
                Some(at) => {
                    super::arrange::turned(turn, super::arrange::turned_size(turn, (w, h)), at)
                }
                None => {
                    let image = super::hot_spot::image_hash((w, h), &rgba);
                    let mut spots = HOT_SPOTS.lock().unwrap_or_else(|e| e.into_inner());
                    let placed = placed();
                    match spots.hot(image, (w, h), (plane_x, plane_y), placed, Instant::now()) {
                        Some(hot) => hot,
                        None => {
                            // Not yet: the image waits, and the pointer is
                            // where it was put.
                            let area = monitor.area();
                            let (x, y) = placed.unwrap_or((plane_x, plane_y));
                            crate::platform::told::say(Some(crate::platform::PointerAt::Desktop(
                                area.x + x,
                                area.y + y,
                            )));
                            return Ok(None);
                        }
                    }
                }
            };
            let hot_x = hot.0.clamp(0, w as i32 - 1);
            let hot_y = hot.1.clamp(0, h as i32 - 1);
            // Where it is, in the layout the viewer is told of: the image
            // drawn at this less its hot spot lands where the card draws it.
            let area = monitor.area();
            crate::platform::told::say(Some(crate::platform::PointerAt::Desktop(
                area.x + plane_x + hot_x,
                area.y + plane_y + hot_y,
            )));
            return Ok(Some((
                plane.fb.id,
                Control::Cursor {
                    width: w as u16,
                    height: h as u16,
                    hot_x: hot_x as u16,
                    hot_y: hot_y as u16,
                    rgba,
                },
            )));
        }
        // No screen draws a pointer of its own: nothing here can say.
        crate::platform::told::say(None);
        Ok(None)
    }

    /// One look: the image to send, when it is not the one sent last.
    pub fn changed(&mut self, last: &mut Option<Control>) -> Option<Control> {
        // The owner's helper has the picture: its shape, at its scale.
        if let Some(shape) = owner_pointer().as_mut() {
            let cursor = shape.take().filter(|c| last.as_ref() != Some(c))?;
            *last = Some(cursor.clone());
            return Some(cursor);
        }
        match self.image() {
            Ok(Some((_, cursor))) if last.as_ref() != Some(&cursor) => {
                *last = Some(cursor.clone());
                Some(cursor)
            }
            _ => None,
        }
    }
}

impl PointerWatcher for ConsolePointer {
    fn for_screen(_: &crate::platform::Screen) -> anyhow::Result<Self> {
        Self::open()
    }

    fn watch(
        mut self,
        stop: &AtomicBool,
        mut send: impl FnMut(Control) -> bool,
    ) -> anyhow::Result<()> {
        // The pointer's job travels on the control channel, and so does
        // the one other thing a viewer of this host needs to hear: which
        // screen it is looking at (`Control::Showing`), told at the start
        // and whenever it changes.
        // A screen that cannot be named, or is another account's, closes
        // the gate to guests (`picture::gate`); after any close the screen
        // is told again, which is the only way it opens.
        let (mut last, mut told) = (None, None);
        let mut closes = crate::picture::gate::closes();
        while !stop.load(Ordering::Relaxed) {
            let seen = crate::picture::gate::closes();
            let screen = seat::console(self.owner).for_viewer();
            if screen.is_err() {
                crate::picture::gate::close();
            }
            if let Ok(screen) = screen
                && (told != Some(screen) || seen != closes)
            {
                (told, closes) = (Some(screen), seen);
                // Shells and files are the owner's helper's, which runs
                // whoever is signed in.
                let shells = super::remote::helper_connected();
                // Linux's service reads its screens itself: one it cannot
                // read ends the session with the reason instead.
                if !send(Control::Showing {
                    screen,
                    shells,
                    unreadable: None,
                    untypeable: None,
                }) {
                    break;
                }
            }
            if let Some(cursor) = self.changed(&mut last)
                && !send(cursor)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    }
}

/// Whether the GPU draws `plane` of `screen` as a session does
/// ([`super::gpu`]): drawn whole, compared with what the processor read of
/// it (`pixels`, BGRA, unturned), timed, and whether NVENC would read the
/// result in place. One line, for `pace doctor console`.
fn gpu_check(
    gpus: &mut Vec<(String, anyhow::Result<Compositor>)>,
    screen: &Screen,
    plane: &Plane,
    files: &[OwnedFd],
    pixels: &[u8],
    turn: u8,
) -> String {
    if !super::gpu::wanted(super::kms::plain_driver(&screen.driver)) {
        return "Its memory is read as it is, not drawn on a GPU (a display chip without one)."
            .to_owned();
    }
    if !gpus.iter().any(|(card, _)| *card == screen.card) {
        gpus.push((screen.card.clone(), Compositor::open(&screen.card)));
    }
    let Some((_, Ok(gpu))) = gpus.iter_mut().find(|(card, _)| *card == screen.card) else {
        let why = gpus
            .iter()
            .find(|(card, _)| *card == screen.card)
            .and_then(|(_, g)| g.as_ref().err().map(|e| format!("{e:#}")))
            .unwrap_or_default();
        return format!("The GPU cannot draw it, so a session reads it on the processor: {why}.");
    };
    let (w, h) = super::arrange::turned_size(turn, (plane.src.2, plane.src.3));
    let wanted = crate::encode::dmabuf_modifiers(crate::encode::dmabuf::ARGB8888);
    let whole = Rect {
        x: 0,
        y: 0,
        width: w,
        height: h,
    };
    let drawn = gpu.canvas(w, h, &wanted).and_then(|()| {
        let started = Instant::now();
        const TIMES: u32 = 30;
        for _ in 0..TIMES {
            gpu.draw(
                screen, &plane.fb, files, plane.src, whole, turn, false, None,
            )?;
            gpu.finish()?;
        }
        let took = started.elapsed() / TIMES;
        let (back, read) = gpu.read(
            whole,
            vec![0u8; w as usize * h as usize * 4],
            0,
            w as usize * 4,
        );
        read?;
        Ok((took, back.unwrap_or_default()))
    });
    let (took, back) = match drawn {
        Ok(drawn) => drawn,
        Err(e) => {
            return format!(
                "The GPU cannot draw it, so a session reads it on the processor: {e:#}."
            );
        }
    };
    // The processor's reading, turned upright, to compare: the same to a
    // step or two (a 10-bit or HDR picture is rounded on each side its own
    // way).
    let mut row = vec![0u8; w as usize * 4];
    let mut off = 0usize;
    for y in 0..h {
        turn_row(pixels, (plane.src.2, plane.src.3), turn, y, &mut row);
        let at = y as usize * w as usize * 4;
        off += row
            .as_chunks::<4>()
            .0
            .iter()
            .zip(back[at..at + row.len()].as_chunks::<4>().0)
            .filter(|(a, b)| (0..3).any(|c| a[c].abs_diff(b[c]) > 2))
            .count();
    }
    let share = off as f64 * 100.0 / (w as f64 * h as f64);
    format!(
        "Drawn on the GPU in {:.2} ms; {}; {}.",
        took.as_secs_f64() * 1000.0,
        if share < 0.1 {
            "the picture matches what the processor read".to_owned()
        } else {
            format!("{share:.1}% of it differs from what the processor read (moving?)")
        },
        if gpu.buffer().is_some() {
            "NVENC reads it there, so the picture never leaves the GPU"
        } else {
            "no encoder here reads it there, so it is read back at the size sent"
        }
    )
}

/// `pace doctor console`: reads each of this computer's screens once, the
/// way the system service does, and says whether it can, so that someone
/// with a graphics card nobody here has run can tell in one command
/// whether its login screen will show. Needs root, as the keeper does;
/// the reading itself is done as the service's account when there is
/// one, so no graphics driver is loaded as root.
pub fn check(shot: Option<&std::path::Path>) -> anyhow::Result<bool> {
    // Whose screen this is, as the keeper asks before and after every
    // picture and the service before every key.
    let held = seat::held();
    // What each later asking costs, the first having opened the login
    // manager's library.
    let started = Instant::now();
    for _ in 0..100 {
        let _ = seat::held();
    }
    let took = started.elapsed() / 100;
    let console = seat::kernel_console().map_or("none".to_owned(), |n| format!("tty{n}"));
    let whose = match &held {
        Ok(None) => "nobody's: no session has it".to_owned(),
        Ok(Some((uid, class))) => format!(
            "user {uid}'s, {}",
            match class {
                super::policy::Class::Greeter => "a login screen",
                super::policy::Class::User => "a desktop or console session",
                super::policy::Class::LockScreen => "a lock screen",
                super::policy::Class::Other => "a session of a kind these rules have no name for",
            }
        ),
        Err(why) => format!("not known ({why})"),
    };
    println!(
        "Whose screen: {whose}. Asked of the kernel (its console is {console}) and the login \
         manager in {} microseconds.",
        took.as_micros()
    );
    let mut files = Vec::new();
    let mut screens = Vec::new();
    for mut card in super::drm::Card::all() {
        match card.screens(true, &mut files, &mut |_, _, _| false) {
            Ok(found) => screens.extend(found),
            Err(e) => println!("{}: cannot be read: {e}", card.path),
        }
    }
    if screens.is_empty() {
        println!(
            "No screen is lit, or none could be read. This needs root (`sudo pace-host \
             console`) and a display driver that shows its framebuffers (KMS). A display \
             that went dark while nobody used it reads as none: move the mouse and run this \
             again (the system service wakes it by itself when a viewer connects)."
        );
        return Ok(false);
    }
    // How each monitor is turned, from the files of whoever is drawing the
    // screen, read now, while this may still be root (the service asks
    // the owner's desktop itself, and the keeper the sign-in screen's).
    let lit: Vec<String> = screens.iter().map(|s| s.name.clone()).collect();
    let home = match &held {
        Ok(Some((uid, super::policy::Class::User | super::policy::Class::LockScreen))) => {
            super::install::account_of(*uid).map(|a| a.home)
        }
        _ => None,
    };
    let mut configs: Vec<std::path::PathBuf> = home
        .iter()
        .flat_map(|h| {
            [
                h.join(".config/kwinoutputconfig.json"),
                h.join(".config/monitors.xml"),
            ]
        })
        .collect();
    configs.extend(
        [
            "/var/lib/gdm/seat0/config/monitors.xml",
            "/var/lib/gdm/.config/monitors.xml",
            "/var/lib/gdm3/.config/monitors.xml",
            "/var/lib/sddm/.config/kwinoutputconfig.json",
            "/var/lib/plasmalogin/.config/kwinoutputconfig.json",
        ]
        .map(std::path::PathBuf::from),
    );
    let places = configs.iter().find_map(|path| {
        let text = super::keeper::read_bounded(path.to_str()?)?;
        super::arrange::from_kwin_config(&text, &lit)
            .or_else(|| super::arrange::from_monitors_xml(&text, &lit))
    });
    let turns: Vec<u8> = screens
        .iter()
        .map(|s| {
            let turn = places
                .iter()
                .flatten()
                .find(|p| p.name == s.name)
                .map_or(0, |p| p.turn);
            super::arrange::upright(turn, picture(s).map_or(0, |p| p.turn))
        })
        .collect();
    // The pictures' files are made now, while this may still be root: the
    // service's account cannot write in the folder of the person who ran
    // `sudo`. They are given to that person, not left to root.
    let mut shots: Vec<Option<(std::path::PathBuf, std::fs::File)>> = Vec::new();
    if let Some(path) = shot {
        let asked = |v: &str| std::env::var(v).ok()?.parse::<u32>().ok();
        let owner = asked("SUDO_UID").zip(asked("SUDO_GID"));
        for (i, screen) in screens.iter().enumerate() {
            if picture(screen).is_none() {
                shots.push(None);
                continue;
            }
            let path = if screens.len() > 1 {
                path.with_file_name(format!(
                    "{}-{i}.png",
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("screen")
                ))
            } else {
                path.to_path_buf()
            };
            let file = std::fs::File::create(&path)
                .with_context(|| format!("cannot write {}", path.display()))?;
            if let Some((uid, gid)) = owner {
                std::os::unix::fs::fchown(&file, Some(uid), Some(gid))
                    .with_context(|| format!("cannot give {} to its owner", path.display()))?;
            }
            shots.push(Some((path, file)));
        }
    }
    // From here nothing needs root: read as the service's account.
    if super::my_uid() == 0
        && let Some((uid, gid)) = super::keeper::ids_of(super::ACCOUNT)
    {
        // With the one group the service's unit gives it (`render`), so
        // that this reads through the graphics driver exactly where the
        // service can.
        let groups: Vec<libc::gid_t> = super::keeper::gid_of("render").into_iter().collect();
        // SAFETY: plain calls that drop this process's groups and user for
        // good; nothing else is running in it yet. `groups` is as long as
        // its length says.
        unsafe {
            libc::setgroups(groups.len(), groups.as_ptr());
            libc::setgid(gid);
            libc::setuid(uid);
        }
    }
    let mut reader = Reader::default();
    let mut gpus: Vec<(String, anyhow::Result<Compositor>)> = Vec::new();
    let mut healthy = true;
    for (i, screen) in screens.iter().enumerate() {
        let Some(plane) = picture(screen) else {
            continue;
        };
        let (w, h) = (plane.src.2, plane.src.3);
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        let stride = w as usize * 4;
        let started = Instant::now();
        let read = reader.rows(screen, &plane.fb, &files, plane.src, |y, row| {
            let at = y as usize * stride;
            pixels[at..at + stride].copy_from_slice(row);
        });
        let fourcc = String::from_utf8_lossy(&plane.fb.format.to_le_bytes()).into_owned();
        let layout = match plane.fb.modifier {
            Some(0) => "plain rows".to_owned(),
            Some(m) => format!("the driver's layout 0x{m:x}"),
            None => "a layout the driver does not name".to_owned(),
        };
        let pointer = match screen.planes.iter().any(|p| p.kind == Kind::Pointer) {
            true => "its pointer is a plane of its own",
            false => "its pointer is drawn into the picture, or hidden",
        };
        match read {
            Ok(()) => {
                let lit = pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] | p[1] | p[2] != 0);
                println!(
                    "{} on {} ({}): {w}x{h}, {fourcc}, {layout}. Read in {:.1} ms, {}; {}{}.",
                    screen.name,
                    screen.card,
                    screen.driver,
                    started.elapsed().as_secs_f64() * 1000.0,
                    match reader.how {
                        Some(super::kms::How::Driver) => "by its graphics driver",
                        _ => "from its memory",
                    },
                    pointer,
                    if lit { "" } else { "; every pixel is black" }
                );
                if turns[i] != 0 {
                    println!(
                        "  Its desktop has it {}: the picture is turned upright, and so is \
                         where a click lands.",
                        if turns[i] == 2 {
                            "upside down"
                        } else {
                            "on its side"
                        }
                    );
                }
                println!(
                    "  {}",
                    gpu_check(&mut gpus, screen, plane, &files, &pixels, turns[i])
                );
                if let Some((path, file)) = shots.get_mut(i).and_then(Option::take) {
                    let (tw, th) = super::arrange::turned_size(turns[i], (w, h));
                    let mut upright = vec![0u8; pixels.len()];
                    for (y, row) in upright.chunks_exact_mut(tw as usize * 4).enumerate() {
                        turn_row(&pixels, (w, h), turns[i], y as u32, row);
                    }
                    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), tw, th);
                    encoder.set_color(png::ColorType::Rgb);
                    encoder.set_depth(png::BitDepth::Eight);
                    let rgb: Vec<u8> = upright
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0]])
                        .collect();
                    encoder.write_header()?.write_image_data(&rgb)?;
                    println!("  Its picture is in {}.", path.display());
                }
            }
            Err(e) => {
                healthy = false;
                println!(
                    "{} on {} ({}): {w}x{h}, {fourcc}, {layout}. It cannot be read: {e:#}.",
                    screen.name, screen.card, screen.driver
                );
                // Made before the read, as root: the service's account
                // cannot delete it again.
                if let Some((path, _)) = shots.get_mut(i).and_then(Option::take) {
                    println!("  {} is left empty.", path.display());
                }
            }
        }
    }
    println!(
        "{}",
        if healthy {
            "The system service can show these screens before anyone signs in."
        } else {
            "A screen that cannot be read is not shown at the sign-in or lock screen."
        }
    );
    Ok(healthy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        platform::{desktop_to_pointer, pointer_to_piece},
        system::arrange::{Place, arranged, on_axes, tests::screen, turned, turned_size},
    };

    /// A pixel that says which monitor it is on (blue) and where, upright
    /// (green and red, mod 256).
    fn tag(monitor: u8, (x, y): (i32, i32)) -> [u8; 4] {
        [monitor + 1, x as u8, y as u8, 255]
    }

    /// The maintainer's desk, a tenth of its size: a 4K monitor at 150%
    /// (here 384x216, 256x144 in KDE's units) between two portrait ones
    /// KWin draws turned into landscape framebuffers, at three heights, as
    /// `kscreen-doctor` reads it out. As one picture, each monitor's
    /// framebuffer is turned upright and lands at its place on the grid of
    /// pixels the viewer is told of, every pixel where it belongs and the
    /// gaps black; a change to one row of one monitor is all that is drawn
    /// again; fitted to a phone, each monitor keeps to its own rectangle;
    /// and a touch at the corners and middle of each monitor in the picture
    /// lands on that monitor, at the place on the desktop it was aimed at.
    #[test]
    fn every_monitor_as_one_picture_is_placed_turned_and_pointed_at() {
        let place = |name: &str, x, y, width, height, turn, primary| Place {
            name: name.into(),
            x,
            y,
            width,
            height,
            turn,
            primary,
        };
        let known = [
            place("DP-1", 0, 9, 108, 192, 3, false),
            place("DP-3", 108, 33, 256, 144, 0, true),
            place("DP-2", 364, 0, 108, 192, 1, false),
        ];
        let screens = [
            screen("DP-1", (192, 108), (192, 108), 0, 1),
            screen("DP-2", (192, 108), (192, 108), 0, 2),
            screen("DP-3", (384, 216), (384, 216), 0, 3),
        ];
        let laid = arranged(&screens, Some(&known));
        // The framebuffers as KWin draws them: each pixel says where it
        // shows on the monitor once turned upright.
        let raws: Vec<Vec<u8>> = laid
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let size = (screens[i].width, screens[i].height);
                let mut raw = Vec::new();
                for y in 0..size.1 as i32 {
                    for x in 0..size.0 as i32 {
                        raw.extend(tag(i as u8, turned(l.turn, size, (x, y))));
                    }
                }
                raw
            })
            .collect();
        let sources: Vec<(u64, Area)> = laid
            .iter()
            .enumerate()
            .map(|(i, l)| (i as u64, l.monitor.area()))
            .collect();
        let mut composite = Composite::keyed(&sources, true);
        let mut row = Vec::new();
        let take_all = |composite: &mut Composite| {
            let mut row = Vec::new();
            for (i, l) in laid.iter().enumerate() {
                let size = (screens[i].width, screens[i].height);
                take_turned(
                    composite,
                    i,
                    &raws[i],
                    size,
                    l.turn,
                    &mut row,
                    &mut CpuPointer::default(),
                );
                composite.took(i);
            }
        };

        // At full size: 600x266, from the portraits' left and top edges.
        composite.layout(None, None);
        take_all(&mut composite);
        let desktop = composite.desktop();
        assert_eq!((desktop.width, desktop.height), (600, 266));
        assert_eq!((composite.width(), composite.height()), (600, 266));
        let grab = composite.grab_all();
        let at = |x: i32, y: i32| {
            let i = (y - desktop.y) as usize * grab.stride + (x - desktop.x) as usize * 4;
            [grab.pixels[i], grab.pixels[i + 1], grab.pixels[i + 2]]
        };
        for y in desktop.y..desktop.bottom() {
            for x in desktop.x..desktop.right() {
                let on = laid.iter().position(|l| l.monitor.area().contains(x, y));
                let want = match on {
                    Some(i) => {
                        let m = laid[i].monitor.area();
                        let t = tag(i as u8, (x - m.x, y - m.y));
                        [t[0], t[1], t[2]]
                    }
                    None => [0; 3],
                };
                assert_eq!(at(x, y), want, "pixel {x},{y}");
            }
        }

        // One row of the 4K changes: that is all that is drawn again.
        let center = laid.iter().position(|l| l.monitor.id == "DP-3").unwrap();
        let mut changed = raws[center].clone();
        let (cx, cy) = (100usize, 50usize);
        changed[(cy * 384 + cx) * 4] ^= 0x80;
        for (i, l) in laid.iter().enumerate() {
            let size = (screens[i].width, screens[i].height);
            let raw = if i == center { &changed } else { &raws[i] };
            take_turned(
                &mut composite,
                i,
                raw,
                size,
                l.turn,
                &mut row,
                &mut CpuPointer::default(),
            );
            composite.took(i);
        }
        let m = laid[center].monitor.area();
        let r = composite.grab_changed().expect("a change").rect;
        let (px, py) = (
            (m.x - desktop.x) as u32 + cx as u32,
            (m.y - desktop.y) as u32 + cy as u32,
        );
        assert!(r.height == 1 && r.width <= 16, "drawn again: {r:?}");
        assert!(r.y == py && (r.x..r.x + r.width).contains(&px));
        assert!(composite.grab_changed().is_none());

        // A touch at each monitor's corners and middle, in the picture, is
        // on that monitor at that pixel; on the desktop, it is where KDE
        // has that pixel (its box is 0,0 to 472,201).
        let screen_area = DesktopArea::of(desktop);
        let pieces: Vec<Piece> = laid
            .iter()
            .map(|l| Piece::whole(DesktopArea::of(l.monitor.area())))
            .collect();
        for l in &laid {
            let m = l.monitor.area();
            for (px, py) in [
                (0, 0),
                (m.width - 1, m.height - 1),
                (m.width / 2, m.height / 2),
            ] {
                let (wx, wy) = desktop_to_pointer(m.x + px as i32, m.y + py as i32, screen_area);
                let (piece, hit) = pointer_to_piece(wx, wy, screen_area, &pieces);
                let piece = piece.expect("a monitor");
                assert_eq!(
                    (piece.area.left, piece.area.top),
                    (m.x, m.y),
                    "{}",
                    l.monitor.id
                );
                assert_eq!(hit, (m.x + px as i32, m.y + py as i32));
                let (fx, fy) = on_axes(&laid, piece.area, px, py).unwrap();
                let want_x = l.at.x as f64 + px as f64 * l.at.width as f64 / m.width as f64;
                let want_y = l.at.y as f64 + py as f64 * l.at.height as f64 / m.height as f64;
                assert!((fx * 471.0 - want_x).abs() < 1e-6, "{} x", l.monitor.id);
                assert!((fy * 200.0 - want_y).abs() < 1e-6, "{} y", l.monitor.id);
            }
        }

        // Fitted to a phone's 300x140: each monitor in its own rectangle of
        // the smaller picture, none bleeding into another or into a gap,
        // and a touch at a monitor's middle still lands on it.
        composite.layout(None, Some((300, 140)));
        take_all(&mut composite);
        let (w, h) = (composite.width(), composite.height());
        assert!(composite.scaled() && w <= 300 && h <= 140, "{w}x{h}");
        let (sx, sy) = (w as f64 / 600.0, h as f64 / 266.0);
        let grab = composite.grab_all();
        for y in 0..h {
            for x in 0..w {
                let blue = grab.pixels[y as usize * grab.stride + x as usize * 4];
                // The desktop pixel at this one's middle.
                let (dx, dy) = (
                    desktop.x + ((x as f64 + 0.5) / sx) as i32,
                    desktop.y + ((y as f64 + 0.5) / sy) as i32,
                );
                let inside = |grow: i32| {
                    laid.iter().position(|l| {
                        let a = l.monitor.area();
                        dx >= a.x - grow
                            && dx < a.right() + grow
                            && dy >= a.y - grow
                            && dy < a.bottom() + grow
                    })
                };
                // Well inside a monitor: its own; well outside: black.
                if let Some(i) = laid.iter().position(|l| {
                    let a = l.monitor.area();
                    dx >= a.x + 3 && dx < a.right() - 3 && dy >= a.y + 3 && dy < a.bottom() - 3
                }) {
                    assert_eq!(blue, i as u8 + 1, "scaled pixel {x},{y}");
                } else if inside(3).is_none() {
                    assert_eq!(blue, 0, "scaled gap {x},{y}");
                }
            }
        }
        for l in &laid {
            let m = l.monitor.area();
            let (fx, fy) = (
                ((m.x - desktop.x) as f64 + m.width as f64 / 2.0) * sx,
                ((m.y - desktop.y) as f64 + m.height as f64 / 2.0) * sy,
            );
            let wire = |v: f64, size: u32| ((v / size as f64) * 65535.0).round() as u16;
            let (piece, _) = pointer_to_piece(wire(fx, w), wire(fy, h), screen_area, &pieces);
            assert_eq!(piece.map(|p| p.area.left), Some(m.x), "{}", l.monitor.id);
        }

        // One monitor alone, a portrait one: its own picture, upright, with
        // even sides.
        let right = laid.iter().position(|l| l.monitor.id == "DP-2").unwrap();
        let mut one = Composite::keyed(&[(0, laid[right].monitor.area())], true);
        one.layout(Some(0), None);
        let size = (screens[right].width, screens[right].height);
        take_turned(
            &mut one,
            0,
            &raws[right],
            size,
            laid[right].turn,
            &mut row,
            &mut CpuPointer::default(),
        );
        one.took(0);
        assert_eq!((one.width(), one.height()), (108, 192));
        let grab = one.grab_all();
        for (x, y) in [(0u32, 0u32), (107, 0), (0, 191), (107, 191), (54, 96)] {
            let i = y as usize * grab.stride + x as usize * 4;
            let t = tag(right as u8, (x as i32, y as i32));
            assert_eq!(&grab.pixels[i..i + 3], &t[..3], "{x},{y}");
        }
    }

    /// The picture a turned monitor's framebuffer is turned into puts each
    /// pixel exactly where `arrange::turned` says, which is where the
    /// pointer's place and image are put too.
    #[test]
    fn the_picture_is_turned_as_the_pointer_is() {
        let size = (6u32, 4u32);
        let mut raw = vec![0u8; (size.0 * size.1 * 4) as usize];
        for y in 0..size.1 {
            for x in 0..size.0 {
                let at = ((y * size.0 + x) * 4) as usize;
                raw[at..at + 4].copy_from_slice(&[x as u8, y as u8, 7, 255]);
            }
        }
        for cw in 0..4u8 {
            let (w, h) = turned_size(cw, size);
            let mut out = vec![0u8; (w * h * 4) as usize];
            for (y, row) in out.chunks_exact_mut(w as usize * 4).enumerate() {
                turn_row(&raw, size, cw, y as u32, row);
            }
            for y in 0..size.1 as i32 {
                for x in 0..size.0 as i32 {
                    let (ux, uy) = turned(cw, size, (x, y));
                    let at = ((uy as u32 * w + ux as u32) * 4) as usize;
                    assert_eq!(&out[at..at + 2], &[x as u8, y as u8], "turn {cw}");
                }
            }
        }
    }
}
