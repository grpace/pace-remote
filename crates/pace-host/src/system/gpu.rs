//! The console's screens drawn into one picture on the GPU
//! (`shim/kms_egl.c`, "The GPU compositor"), so a framebuffer never comes
//! to system memory: each monitor's framebuffer, as the keeper hands it
//! over, is drawn into a canvas of the GPU's own at the size the picture is
//! sent at, turned upright, decoded from HDR, and scaled there. An encoder
//! on the same GPU reads the canvas where it is (`Link::Dmabuf`, NVENC);
//! any other is handed the canvas read back, a quarter of a 4K monitor's
//! bytes at a phone's size.
//!
//! A framebuffer says nothing of what changed in it. A screen that
//! flipped to another changed where it is drawn; one that did not is
//! compared with what the canvas holds of it, on the GPU, a tile at a
//! time.
//!
//! [`TestScreen`] is the bench's stand-in for a desktop: buffers laid out
//! as the GPU lays out what it shows, painted with motion over the whole
//! screen at a desktop's pace, for timing this path without reading
//! anyone's screen (`pace doctor bench --console-test`).

use super::{
    drm::{Framebuffer, Screen},
    guarded::{Guarded, Serve},
};
use crate::encode::{Rect, dmabuf};
use anyhow::Context;
use std::{
    ffi::{CStr, CString, c_char, c_int},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::Duration,
};

/// One framebuffer and where it is drawn, as the shim takes it
/// (`pace_kms_gpu_layer`).
#[repr(C)]
struct RawLayer {
    width: u32,
    height: u32,
    fourcc: u32,
    has_modifier: c_int,
    modifier: u64,
    layers: c_int,
    fds: [c_int; 4],
    offsets: [u32; 4],
    pitches: [u32; 4],
    src: [u32; 4],
    dst: [u32; 4],
}

#[repr(C)]
struct RawGpu {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn pace_kms_gpu_open(node: *const c_char, err: *mut c_char, err_len: usize) -> *mut RawGpu;
    fn pace_kms_gpu_close(gpu: *mut RawGpu);
    fn pace_kms_gpu_rest(gpu: *mut RawGpu);
    fn pace_kms_gpu_canvas(
        gpu: *mut RawGpu,
        width: u32,
        height: u32,
        modifiers: *const u64,
        n_modifiers: c_int,
        fd: *mut c_int,
        fourcc: *mut u32,
        modifier: *mut u64,
        offset: *mut u32,
        pitch: *mut u32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pace_kms_gpu_draw(
        gpu: *mut RawGpu,
        width: u32,
        height: u32,
        fourcc: u32,
        has_modifier: c_int,
        modifier: u64,
        layers: c_int,
        fds: *const c_int,
        offsets: *const u32,
        pitches: *const u32,
        src: *const u32,
        dst: *const u32,
        turn: c_int,
        pq: c_int,
        compare: c_int,
        over: *const RawLayer,
        changed: *mut u32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pace_kms_gpu_finish(gpu: *mut RawGpu, err: *mut c_char, err_len: usize) -> c_int;
    fn pace_kms_gpu_read(
        gpu: *mut RawGpu,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        out: *mut u8,
        stride: u32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pace_kms_gpu_test_buffers(
        gpu: *mut RawGpu,
        width: u32,
        height: u32,
        fourcc: u32,
        count: c_int,
        fds: *mut c_int,
        offsets: *mut u32,
        pitches: *mut u32,
        modifier: *mut u64,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
    fn pace_kms_gpu_test_paint(
        gpu: *mut RawGpu,
        index: c_int,
        time: f32,
        err: *mut c_char,
        err_len: usize,
    ) -> c_int;
}

const ERR_LEN: usize = 256;

fn said(err: &[u8]) -> String {
    CStr::from_bytes_until_nul(err)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Whether the console's screens may be drawn on the GPU: not for a
/// driver whose framebuffers are plain memory (a virtual machine's, which
/// are cheaper mapped), and never with `PACE_KMS_GPU=0`, which reads them
/// on the processor where the GPU's picture is wrong (docs/linux.md).
/// `PACE_TEST_GPU` tries it everywhere, to fail ([`super::guarded`]).
pub fn wanted(plain: bool) -> bool {
    if super::guarded::test_fault().is_some() {
        return true;
    }
    !plain && std::env::var_os("PACE_KMS_GPU").is_none_or(|v| v != "0")
}

/// The canvas: what an encoder imports.
struct Canvas {
    fd: OwnedFd,
    buffer: dmabuf::Buffer,
    /// Made in one of the layouts the encoder said it imports.
    for_encoder: bool,
}

/// The compositor on one card, as the shim has it: used on one thread at
/// a time ([`Compositor`] keeps it on one of its own), or by the bench's
/// stand-in.
pub struct Gpu {
    raw: *mut RawGpu,
    canvas: Option<Canvas>,
    serial: u32,
}

// SAFETY: the shim's context is current on one thread at a time: `rest`
// lets go of it before the compositor moves, and a thread it is still
// current on makes the next call fail cleanly (EGL refuses to make it
// current twice), never misbehave. `&mut self` keeps calls from
// overlapping.
unsafe impl Send for Gpu {}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: the handle came from pace_kms_gpu_open and is closed
        // once.
        unsafe { pace_kms_gpu_close(self.raw) }
    }
}

impl Gpu {
    /// The compositor on the GPU that drives `card`.
    fn open(card: &str) -> anyhow::Result<Self> {
        let node =
            super::kms::render_node(card).with_context(|| format!("{card} has no render node"))?;
        let node_c = CString::new(node.clone())?;
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a NUL-terminated path and a buffer of the length given.
        let raw = unsafe { pace_kms_gpu_open(node_c.as_ptr(), err.as_mut_ptr().cast(), err.len()) };
        anyhow::ensure!(!raw.is_null(), "{} ({node})", said(&err));
        Ok(Self {
            raw,
            canvas: None,
            serial: 0,
        })
    }

    /// Lets go of the calling thread, before the compositor is used on
    /// another.
    fn rest(&mut self) {
        // SAFETY: a live compositor.
        unsafe { pace_kms_gpu_rest(self.raw) }
    }

    /// Makes the canvas `width` by `height`, black, in one of `modifiers`
    /// (the layouts the encoder on this GPU imports; none for any).
    fn canvas(&mut self, width: u32, height: u32, modifiers: &[u64]) -> anyhow::Result<()> {
        self.canvas = None;
        let (mut fd, mut fourcc, mut modifier, mut offset, mut pitch) = (-1, 0, 0, 0, 0);
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a live compositor, `modifiers` as long as said, and
        // writable out-parameters.
        let rc = unsafe {
            pace_kms_gpu_canvas(
                self.raw,
                width,
                height,
                modifiers.as_ptr(),
                modifiers.len() as c_int,
                &mut fd,
                &mut fourcc,
                &mut modifier,
                &mut offset,
                &mut pitch,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        anyhow::ensure!(rc == 0, "{}", said(&err));
        anyhow::ensure!(fd >= 0, "the GPU would not hand out its picture");
        // SAFETY: the shim returned a new descriptor that is now ours.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        self.serial = self.serial.wrapping_add(1);
        tracing::debug!(
            "the GPU's picture is {width}x{height}, layout {modifier:#x}{}",
            if modifiers.contains(&modifier) {
                ", which the encoder imports"
            } else {
                ", which no encoder here said it imports"
            }
        );
        self.canvas = Some(Canvas {
            buffer: dmabuf::Buffer {
                fd: fd.as_raw_fd(),
                fourcc,
                modifier,
                offset,
                stride: pitch,
                width,
                height,
                serial: self.serial,
            },
            fd,
            for_encoder: modifiers.contains(&modifier),
        });
        Ok(())
    }

    /// The canvas as an encoder imports it, when it was made in a layout
    /// that encoder named.
    fn buffer(&self) -> Option<dmabuf::Buffer> {
        self.canvas
            .as_ref()
            .filter(|c| c.for_encoder && c.fd.as_raw_fd() >= 0)
            .map(|c| c.buffer)
    }

    /// Draws `src` of framebuffer `fb` into the canvas's `dst`, turned
    /// `turn` quarter turns clockwise, decoded from PQ with `pq`, and
    /// `over` blended over it. With `compare`, only what differs from what
    /// the canvas holds there is drawn, and that is what is returned;
    /// otherwise `dst`. `None` when nothing changed.
    #[allow(clippy::too_many_arguments)]
    fn draw(
        &mut self,
        fb: &Fb,
        src: [u32; 4],
        dst: Rect,
        turn: u8,
        pq: bool,
        compare: bool,
        over: Option<&OverFb>,
    ) -> anyhow::Result<Option<Rect>> {
        anyhow::ensure!(self.canvas.is_some(), "the GPU has no picture to draw into");
        let fds = fb.raw_fds();
        let dst = [dst.x, dst.y, dst.width, dst.height];
        let over = over.map(|o| RawLayer {
            width: o.fb.width,
            height: o.fb.height,
            fourcc: o.fb.format,
            has_modifier: o.fb.modifier.is_some() as c_int,
            modifier: o.fb.modifier.unwrap_or(0),
            layers: o.fb.layers as c_int,
            fds: o.fb.raw_fds(),
            offsets: o.fb.offsets,
            pitches: o.fb.pitches,
            src: o.src,
            dst: [o.dst.x, o.dst.y, o.dst.width, o.dst.height],
        });
        let mut changed = [0u32; 4];
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a live compositor; the arrays hold `layers` valid
        // entries (and four rectangles' numbers), each descriptor is open
        // for the call (`fb` and `over`'s own them), `over` is null or a
        // layer that outlives the call; the shim checks every rectangle
        // against its framebuffer and the canvas.
        let rc = unsafe {
            pace_kms_gpu_draw(
                self.raw,
                fb.width,
                fb.height,
                fb.format,
                fb.modifier.is_some() as c_int,
                fb.modifier.unwrap_or(0),
                fb.layers as c_int,
                fds.as_ptr(),
                fb.offsets.as_ptr(),
                fb.pitches.as_ptr(),
                src.as_ptr(),
                dst.as_ptr(),
                turn as c_int,
                pq as c_int,
                compare as c_int,
                over.as_ref()
                    .map_or(std::ptr::null(), |o| o as *const RawLayer),
                changed.as_mut_ptr(),
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        anyhow::ensure!(rc == 0, "{}", said(&err));
        Ok((changed[2] > 0 && changed[3] > 0).then_some(Rect {
            x: changed[0],
            y: changed[1],
            width: changed[2],
            height: changed[3],
        }))
    }

    /// Waits for the GPU to have drawn everything, so another context
    /// (an encoder's) reads the canvas whole.
    fn finish(&mut self) -> anyhow::Result<()> {
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a live compositor and a buffer of the length given.
        let rc = unsafe { pace_kms_gpu_finish(self.raw, err.as_mut_ptr().cast(), err.len()) };
        anyhow::ensure!(rc == 0, "{}", said(&err));
        Ok(())
    }

    /// Reads `r` of the canvas into `out` as BGRA, `stride` bytes a row,
    /// the first at `out[0]`.
    fn read(&mut self, r: Rect, out: &mut [u8], stride: usize) -> anyhow::Result<()> {
        let needed = stride * (r.height as usize).saturating_sub(1) + r.width as usize * 4;
        anyhow::ensure!(
            r.width > 0 && r.height > 0 && out.len() >= needed && stride.is_multiple_of(4),
            "{} bytes is too few for {}x{} of the picture",
            out.len(),
            r.width,
            r.height
        );
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a live compositor; `out` holds every row the shim
        // writes (checked above), and it checks `r` against the canvas.
        let rc = unsafe {
            pace_kms_gpu_read(
                self.raw,
                r.x,
                r.y,
                r.width,
                r.height,
                out.as_mut_ptr(),
                stride as u32,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        anyhow::ensure!(rc == 0, "{}", said(&err));
        Ok(())
    }
}

impl Gpu {
    /// Paints test buffer `index` as the stand-in desktop looks `time`
    /// seconds in, and waits for the GPU to have painted it.
    fn paint(&mut self, index: usize, time: f32) -> anyhow::Result<()> {
        let mut err = [0u8; ERR_LEN];
        // SAFETY: a live compositor; the shim checks `index` against the
        // test buffers it made.
        let rc = unsafe {
            pace_kms_gpu_test_paint(
                self.raw,
                index as c_int,
                time,
                err.as_mut_ptr().cast(),
                err.len(),
            )
        };
        anyhow::ensure!(rc == 0, "{}", said(&err));
        Ok(())
    }
}

/// How long the GPU may take to open (its driver started, a context
/// made, two small programs compiled), and to answer each call after:
/// a frame's drawing takes milliseconds, so either is a GPU that is not
/// going to answer soon, and the screens are read without it instead.
const OPEN_WITHIN: Duration = Duration::from_secs(3);
const CALL_WITHIN: Duration = Duration::from_secs(2);

/// A framebuffer as the GPU's thread is handed it: its shape, and its
/// memory's files, its own copies (the thread may outlive the look that
/// read them).
pub struct Fb {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: u32,
    pub(super) modifier: Option<u64>,
    pub(super) layers: usize,
    fds: [Option<OwnedFd>; 4],
    pub(super) offsets: [u32; 4],
    pub(super) pitches: [u32; 4],
}

impl Fb {
    /// `fb`, its memory in `files`.
    pub fn of(fb: &Framebuffer, files: &[OwnedFd]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (1..=4).contains(&fb.layers.len()),
            "a framebuffer of {} layers",
            fb.layers.len()
        );
        let mut fds = [None, None, None, None];
        let (mut offsets, mut pitches) = ([0u32; 4], [0u32; 4]);
        for (i, layer) in fb.layers.iter().enumerate() {
            let file = layer
                .file
                .and_then(|f| files.get(f))
                .context("the framebuffer came without its memory")?;
            fds[i] = Some(file.try_clone()?);
            offsets[i] = layer.offset;
            pitches[i] = layer.pitch;
        }
        Ok(Self {
            width: fb.width,
            height: fb.height,
            format: fb.format,
            modifier: fb.modifier,
            layers: fb.layers.len(),
            fds,
            offsets,
            pitches,
        })
    }

    /// Its files' descriptors, for the shim: open as long as `self` is.
    pub(super) fn raw_fds(&self) -> [c_int; 4] {
        let mut fds = [-1 as c_int; 4];
        for (fd, file) in fds.iter_mut().zip(&self.fds) {
            if let Some(file) = file {
                *fd = file.as_raw_fd();
            }
        }
        fds
    }
}

/// A framebuffer blended over a screen as it is drawn (the pointer's), and
/// where: `src` of it, into the canvas's `dst`.
pub struct OverFb {
    fb: Fb,
    src: [u32; 4],
    dst: Rect,
}

/// A framebuffer to blend over a screen ([`Compositor::draw`]).
pub struct Over<'a> {
    pub fb: &'a Framebuffer,
    pub src: (u32, u32, u32, u32),
    pub dst: Rect,
}

/// What the compositor's thread is asked.
pub enum Ask {
    Canvas {
        width: u32,
        height: u32,
        modifiers: Vec<u64>,
    },
    Draw {
        fb: Fb,
        src: [u32; 4],
        dst: Rect,
        turn: u8,
        pq: bool,
        compare: bool,
        over: Option<OverFb>,
    },
    Finish,
    /// Read `r` into `out` from `start`, `stride` bytes a row: `out` goes
    /// there and back.
    Read {
        r: Rect,
        out: Vec<u8>,
        start: usize,
        stride: usize,
    },
}

pub enum Answer {
    Canvas(anyhow::Result<Option<dmabuf::Buffer>>),
    Drew(anyhow::Result<Option<Rect>>),
    Finished(anyhow::Result<()>),
    Read(Vec<u8>, anyhow::Result<()>),
}

impl Serve for Gpu {
    type Ask = Ask;
    type Answer = Answer;

    fn serve(&mut self, ask: Ask) -> Answer {
        match ask {
            Ask::Canvas {
                width,
                height,
                modifiers,
            } => Answer::Canvas(
                self.canvas(width, height, &modifiers)
                    .map(|()| self.buffer()),
            ),
            Ask::Draw {
                fb,
                src,
                dst,
                turn,
                pq,
                compare,
                over,
            } => Answer::Drew(self.draw(&fb, src, dst, turn, pq, compare, over.as_ref())),
            Ask::Finish => Answer::Finished(self.finish()),
            Ask::Read {
                r,
                mut out,
                start,
                stride,
            } => {
                let read = match out.get_mut(start..) {
                    Some(at) => self.read(r, at, stride),
                    None => Err(anyhow::anyhow!("the picture is smaller than its rectangle")),
                };
                Answer::Read(out, read)
            }
        }
    }
}

/// The compositor on one card, on a thread of its own ([`super::guarded`]):
/// a call the driver does not return from in time fails, and the GPU is
/// left behind, instead of the session waiting on it. Its context stays
/// current on that thread, so it is never made current again on another.
pub struct Compositor {
    guarded: Guarded<Gpu>,
    card: String,
    /// The canvas as an encoder imports it, when it was made in a layout
    /// that encoder named.
    buffer: Option<dmabuf::Buffer>,
}

impl Compositor {
    /// The compositor on the GPU that drives `card`, if it opens in time.
    pub fn open(card: &str) -> anyhow::Result<Self> {
        let on = card.to_owned();
        let guarded = Guarded::open(
            "console gpu",
            card,
            "opening the GPU",
            OPEN_WITHIN,
            move || {
                super::guarded::test_call()?;
                Gpu::open(&on)
            },
        )?;
        Ok(Self {
            guarded,
            card: card.to_owned(),
            buffer: None,
        })
    }

    pub fn card(&self) -> &str {
        &self.card
    }

    fn ask(&mut self, ask: Ask, what: &'static str) -> anyhow::Result<Answer> {
        self.guarded.ask(ask, what, CALL_WITHIN)
    }

    /// Makes the canvas `width` by `height`, black, in one of `modifiers`
    /// (the layouts the encoder on this GPU imports; none for any).
    pub fn canvas(&mut self, width: u32, height: u32, modifiers: &[u64]) -> anyhow::Result<()> {
        self.buffer = None;
        let modifiers = modifiers.to_vec();
        match self.ask(
            Ask::Canvas {
                width,
                height,
                modifiers,
            },
            "making its picture",
        )? {
            Answer::Canvas(made) => {
                self.buffer = made?;
                Ok(())
            }
            _ => anyhow::bail!("the GPU's thread answered another question"),
        }
    }

    /// The canvas as an encoder imports it, when it was made in a layout
    /// that encoder named.
    pub fn buffer(&self) -> Option<dmabuf::Buffer> {
        self.buffer
    }

    /// Draws `src` of `screen`'s framebuffer `fb` (its memory in `files`)
    /// into the canvas's `dst`, turned `turn` quarter turns clockwise, and
    /// `over` (the pointer, its memory in `files` too) blended over it.
    /// With `compare`, only what differs from what the canvas holds there
    /// is drawn, and that is what is returned; otherwise `dst`. `None`
    /// when nothing changed.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        screen: &Screen,
        fb: &Framebuffer,
        files: &[OwnedFd],
        src: (u32, u32, u32, u32),
        dst: Rect,
        turn: u8,
        compare: bool,
        over: Option<Over<'_>>,
    ) -> anyhow::Result<Option<Rect>> {
        let over = match over {
            Some(o) => Some(OverFb {
                fb: Fb::of(o.fb, files)?,
                src: [o.src.0, o.src.1, o.src.2, o.src.3],
                dst: o.dst,
            }),
            None => None,
        };
        let ask = Ask::Draw {
            over,
            fb: Fb::of(fb, files)?,
            src: [src.0, src.1, src.2, src.3],
            dst,
            turn,
            pq: screen.hdr && super::kms::is_float(fb.format),
            compare,
        };
        match self.ask(ask, "drawing the screen")? {
            Answer::Drew(drew) => drew.with_context(|| screen.name.clone()),
            _ => anyhow::bail!("the GPU's thread answered another question"),
        }
    }

    /// Waits for the GPU to have drawn everything, so another context
    /// (an encoder's) reads the canvas whole.
    pub fn finish(&mut self) -> anyhow::Result<()> {
        match self.ask(Ask::Finish, "drawing the picture")? {
            Answer::Finished(done) => done,
            _ => anyhow::bail!("the GPU's thread answered another question"),
        }
    }

    /// Reads `r` of the canvas into `out` from `start` as BGRA, `stride`
    /// bytes a row. `out` comes back, unless the GPU did not answer in
    /// time: then it stays with the thread left behind.
    pub fn read(
        &mut self,
        r: Rect,
        out: Vec<u8>,
        start: usize,
        stride: usize,
    ) -> (Option<Vec<u8>>, anyhow::Result<()>) {
        let ask = Ask::Read {
            r,
            out,
            start,
            stride,
        };
        match self.ask(ask, "reading the picture back") {
            Ok(Answer::Read(out, read)) => (Some(out), read),
            Ok(_) => (
                None,
                Err(anyhow::anyhow!(
                    "the GPU's thread answered another question"
                )),
            ),
            Err(e) => (None, Err(e)),
        }
    }
}

/// The bench's stand-in for a desktop on this computer's GPU: four
/// buffers laid out as the GPU lays out what it shows, of `fourcc`, each
/// painted in turn with motion over the whole screen at `fps`, as a
/// desktop draws a game, on a thread of its own, and a pointer plane that
/// moves across it with each flip (a square of a fifth buffer). Reading it
/// reads nobody's screen.
pub struct TestScreen {
    pub screen: Screen,
    fds: Vec<OwnedFd>,
    /// Each buffer's offset and pitch.
    layout: Vec<(u32, u32)>,
    /// The buffer shown now, and how many times the screen flipped.
    shown: std::sync::Arc<std::sync::atomic::AtomicU32>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    painter: Option<std::thread::JoinHandle<()>>,
}

const TEST_BUFFERS: usize = 4;
/// The test screen's pointer: the buffer after the screen's, and the size
/// of the square of it shown.
const TEST_POINTER: usize = TEST_BUFFERS;
const TEST_POINTER_SIDE: u32 = 64;

impl TestScreen {
    /// On the GPU that drives `card` (one of `/dev/dri/card*`).
    pub fn open(
        card: &str,
        width: u32,
        height: u32,
        fourcc: u32,
        fps: u32,
    ) -> anyhow::Result<Self> {
        let (made, mut fds, offsets, pitches, modifier) = {
            let mut gpu = Gpu::open(card)?;
            let mut fds = [-1 as c_int; TEST_BUFFERS + 1];
            let (mut offsets, mut pitches, mut modifier) =
                ([0u32; TEST_BUFFERS + 1], [0u32; TEST_BUFFERS + 1], 0u64);
            let mut err = [0u8; ERR_LEN];
            // SAFETY: a live compositor and arrays of TEST_BUFFERS + 1 entries.
            let rc = unsafe {
                pace_kms_gpu_test_buffers(
                    gpu.raw,
                    width,
                    height,
                    fourcc,
                    (TEST_BUFFERS + 1) as c_int,
                    fds.as_mut_ptr(),
                    offsets.as_mut_ptr(),
                    pitches.as_mut_ptr(),
                    &mut modifier,
                    err.as_mut_ptr().cast(),
                    err.len(),
                )
            };
            // SAFETY: each descriptor the shim returned is new and ours.
            let owned: Vec<OwnedFd> = fds
                .iter()
                .filter(|&&fd| fd >= 0)
                .map(|&fd| unsafe { OwnedFd::from_raw_fd(fd) })
                .collect();
            anyhow::ensure!(rc == 0, "{}", said(&err));
            // The pointer's buffer is painted once, a moment into the motion.
            gpu.paint(TEST_POINTER, 1.0)?;
            gpu.rest();
            (gpu, owned, offsets, pitches, modifier)
        };
        let shown = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let painter = {
            let (shown, stop) = (shown.clone(), stop.clone());
            let mut gpu = made;
            std::thread::Builder::new()
                .name("test screen".into())
                .spawn(move || {
                    let started = std::time::Instant::now();
                    let frame = std::time::Duration::from_secs_f64(1.0 / fps.max(1) as f64);
                    let mut next = started;
                    let mut flips = 0u32;
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        flips += 1;
                        let index = (flips as usize) % TEST_BUFFERS;
                        if let Err(e) = gpu.paint(index, started.elapsed().as_secs_f32()) {
                            tracing::warn!("the test screen stopped: {e:#}");
                            return;
                        }
                        shown.store(flips, std::sync::atomic::Ordering::Release);
                        next += frame;
                        let now = std::time::Instant::now();
                        if next > now {
                            std::thread::sleep(next - now);
                        } else {
                            next = now;
                        }
                    }
                })?
        };
        fds.truncate(TEST_BUFFERS + 1);
        let layer = |i: usize| super::drm::Layer {
            file: Some(i),
            offset: offsets[i],
            pitch: pitches[i],
        };
        let driver = std::fs::read_link(format!(
            "/sys/class/drm/{}/device/driver",
            std::path::Path::new(card)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
        ))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_default();
        let screen = Screen {
            card: card.to_owned(),
            driver,
            crtc: 1,
            name: "Test-1".to_owned(),
            width,
            height,
            planes: vec![super::drm::Plane {
                kind: super::drm::Kind::Picture,
                fb: Framebuffer {
                    id: 0,
                    width,
                    height,
                    format: fourcc,
                    modifier: Some(modifier),
                    layers: vec![layer(0)],
                },
                x: 0,
                y: 0,
                width,
                height,
                src: (0, 0, width, height),
                hotspot: None,
                turn: 0,
            }],
            hdr: false,
        };
        Ok(Self {
            screen,
            fds,
            layout: offsets.into_iter().zip(pitches).collect(),
            shown,
            stop,
            painter: Some(painter),
        })
    }

    /// The screen as the keeper would hand it over now: the framebuffer
    /// shown, numbered by how many times the screen flipped, and its
    /// memory when `files` asks.
    pub fn now(&self, files: bool) -> anyhow::Result<(Vec<Screen>, Vec<OwnedFd>)> {
        let flips = self.shown.load(std::sync::atomic::Ordering::Acquire);
        let index = flips as usize % TEST_BUFFERS;
        let mut screen = self.screen.clone();
        let plane = &mut screen.planes[0];
        plane.fb.id = flips.max(1);
        let mut out = Vec::new();
        let (offset, pitch) = self.layout[index];
        plane.fb.layers[0] = super::drm::Layer {
            file: files.then_some(0),
            offset,
            pitch,
        };
        if files {
            out.push(self.fds[index].try_clone()?);
            out.push(self.fds[TEST_POINTER].try_clone()?);
        }
        // The pointer, a step further along with each flip.
        let side = TEST_POINTER_SIDE.min(screen.width).min(screen.height);
        let (offset, pitch) = self.layout[TEST_POINTER];
        let mut fb = screen.planes[0].fb.clone();
        fb.id = u32::MAX;
        fb.layers[0] = super::drm::Layer {
            file: files.then_some(1),
            offset,
            pitch,
        };
        let span = |of: u32, step: u32| ((flips * step) % (of - side + 1).max(1)) as i32;
        screen.planes.push(super::drm::Plane {
            kind: super::drm::Kind::Pointer,
            fb,
            x: span(screen.width, 7),
            y: span(screen.height, 3),
            width: side,
            height: side,
            src: (0, 0, side, side),
            hotspot: None,
            turn: 0,
        });
        Ok((vec![screen], out))
    }
}

impl Drop for TestScreen {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(painter) = self.painter.take() {
            let _ = painter.join();
        }
    }
}
