//! Screens on X11, through RandR.
//!
//! **A screen the viewer's size** is made one of three ways, by what the
//! server has (`way`):
//!
//! - *Resized.* The server's one lit output is not a real monitor: it has
//!   no EDID, and no graphics driver stands behind the server (Xvnc, Xvfb,
//!   Xephyr, the dummy driver: a computer with no screen). A mode of the
//!   viewer's size is added to it and set, and the root window follows.
//! - *Bare.* No output is lit at all (a graphics card with nothing plugged
//!   in). The root window is given the viewer's size and a RandR monitor
//!   is defined over it, so window managers treat it as a screen.
//! - *Spare.* Real monitors are lit. A disconnected output with a free
//!   CRTC is lit beside them at the viewer's size, which kernel drivers
//!   allow (the port is driven with nothing listening) and NVIDIA's own
//!   driver does not. A root window larger than its monitors would not do:
//!   the server keeps the pointer on lit outputs.
//!
//! Everything is put back when the `Fitted` is dropped, and by the watcher
//! (`guard`) if the host dies first.
//!
//! **The privacy screen** sets the brightness table of every lit output
//! but the made screen's to black (`blank`). The picture on the wire is
//! read from the root window, before that table, so the viewer sees the
//! screen and the monitor shows black. Turning the monitor off with DPMS
//! would not last: the server turns it back on at the next key or pointer
//! event, the viewer's included.

use super::{
    Fit,
    guard::{Guard, Undo},
};
use anyhow::{Context, bail};
use pace_protocol::monitor::{Join, Offer};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use x11rb::{
    CURRENT_TIME, NONE,
    connection::Connection,
    protocol::{
        randr::{self, ConnectionExt as _},
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

/// The RandR monitor defined over a root window that had no output lit.
const BARE_MONITOR: &str = "Fitted";

struct Server {
    conn: RustConnection,
    root: u32,
    display: Option<String>,
}

fn connect(display: Option<&str>) -> anyhow::Result<Server> {
    let (conn, screen) = RustConnection::connect(display).with_context(|| {
        format!(
            "cannot connect to X display {}",
            display.unwrap_or("$DISPLAY")
        )
    })?;
    let root = conn.setup().roots[screen].root;
    let version = conn
        .randr_query_version(1, 5)?
        .reply()
        .context("the X server has no RandR extension")?;
    if (version.major_version, version.minor_version) < (1, 3) {
        bail!(
            "the X server's RandR is version {}.{}, and 1.3 is the least that changes screens",
            version.major_version,
            version.minor_version
        );
    }
    Ok(Server {
        conn,
        root,
        display: display.map(str::to_owned),
    })
}

struct Output {
    id: randr::Output,
    name: String,
    connected: bool,
    /// The CRTC that lights it, or 0.
    crtc: randr::Crtc,
    /// The CRTCs that could.
    crtcs: Vec<randr::Crtc>,
    modes: Vec<randr::Mode>,
    /// Whether it carries a monitor's EDID: a real monitor is plugged in.
    edid: bool,
}

struct Crtc {
    id: randr::Crtc,
    x: i16,
    y: i16,
    width: u16,
    height: u16,
    mode: randr::Mode,
    rotation: randr::Rotation,
    outputs: Vec<randr::Output>,
}

impl Crtc {
    fn lit(&self) -> bool {
        self.mode != NONE && !self.outputs.is_empty()
    }
}

/// The root window's size, in pixels and millimeters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Root {
    width: u16,
    height: u16,
    mm: (u32, u32),
}

struct Layout {
    outputs: Vec<Output>,
    crtcs: Vec<Crtc>,
    /// Every mode the server knows, by name.
    modes: Vec<(String, randr::Mode)>,
    /// Each mode's size in pixels.
    sizes: Vec<(randr::Mode, u16, u16)>,
    /// Graphics drivers behind the server; none for a virtual one.
    providers: usize,
    root: Root,
}

fn read(server: &Server) -> anyhow::Result<Layout> {
    let conn = &server.conn;
    let resources = conn
        .randr_get_screen_resources_current(server.root)?
        .reply()
        .context("the X server would not list its outputs")?;
    let edid = conn.intern_atom(false, b"EDID")?.reply()?.atom;
    let mut outputs = Vec::new();
    for &id in &resources.outputs {
        let info = conn.randr_get_output_info(id, CURRENT_TIME)?.reply()?;
        let properties = conn
            .randr_list_output_properties(id)?
            .reply()
            .map(|r| r.atoms)
            .unwrap_or_default();
        outputs.push(Output {
            id,
            name: String::from_utf8_lossy(&info.name).into_owned(),
            connected: info.connection == randr::Connection::CONNECTED,
            crtc: info.crtc,
            crtcs: info.crtcs,
            modes: info.modes,
            edid: properties.contains(&edid),
        });
    }
    let mut crtcs = Vec::new();
    for &id in &resources.crtcs {
        let info = conn.randr_get_crtc_info(id, CURRENT_TIME)?.reply()?;
        crtcs.push(Crtc {
            id,
            x: info.x,
            y: info.y,
            width: info.width,
            height: info.height,
            mode: info.mode,
            rotation: info.rotation,
            outputs: info.outputs,
        });
    }
    // Mode names come as one run of bytes, each mode saying how many are
    // its own.
    let sizes = resources
        .modes
        .iter()
        .map(|m| (m.id, m.width, m.height))
        .collect();
    let mut modes = Vec::new();
    let mut at = 0usize;
    for mode in &resources.modes {
        let end = (at + mode.name_len as usize).min(resources.names.len());
        modes.push((
            String::from_utf8_lossy(&resources.names[at..end]).into_owned(),
            mode.id,
        ));
        at = end;
    }
    let providers = conn
        .randr_get_providers(server.root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map_or(0, |r| r.providers.len());
    let geometry = conn.get_geometry(server.root)?.reply()?;
    let screen = &conn.setup().roots[0];
    // Millimeters that keep the dots per inch the desktop was started
    // with, whatever size the root window takes.
    let mm = |px: u16, was_px: u16, was_mm: u16| {
        if was_px == 0 || was_mm == 0 {
            px as u32 * 254 / 960
        } else {
            px as u32 * was_mm as u32 / was_px as u32
        }
    };
    Ok(Layout {
        outputs,
        crtcs,
        modes,
        sizes,
        providers,
        root: Root {
            width: geometry.width,
            height: geometry.height,
            mm: (
                mm(
                    geometry.width,
                    screen.width_in_pixels,
                    screen.width_in_millimeters,
                ),
                mm(
                    geometry.height,
                    screen.height_in_pixels,
                    screen.height_in_millimeters,
                ),
            ),
        },
    })
}

/// How a screen is made on this server.
enum Way {
    Resized {
        output: randr::Output,
        crtc: randr::Crtc,
    },
    Bare,
    Spare {
        output: randr::Output,
        crtc: randr::Crtc,
        /// Where it goes: right of everything lit.
        x: i16,
    },
}

fn way(layout: &Layout, beside: bool) -> Result<Way, String> {
    let lit: Vec<&Crtc> = layout.crtcs.iter().filter(|c| c.lit()).collect();
    if lit.is_empty() {
        return Ok(Way::Bare);
    }
    let spare = spare(layout, &lit);
    // A screen asked for beside the monitors takes a spare output where
    // there is one, even on a server with one virtual output lit (the
    // dummy driver has spares; Xvnc has none).
    if !(beside && spare.is_some())
        && let Some(only) = only_virtual(layout, &lit)
    {
        return Ok(only);
    }
    spare.ok_or_else(|| {
        "its X server has no spare output to make a screen on: every output its graphics \
         driver has is in use"
            .to_owned()
    })
}

/// The server's one lit output, when it is not a real monitor: no EDID,
/// and no graphics driver behind the server (Xvnc, Xvfb, the dummy
/// driver: a computer with no screen), whose size a screen takes.
fn only_virtual(layout: &Layout, lit: &[&Crtc]) -> Option<Way> {
    let [only] = lit[..] else {
        return None;
    };
    let output = layout.outputs.iter().find(|o| o.crtc == only.id)?;
    (layout.providers == 0 && !output.edid).then_some(Way::Resized {
        output: output.id,
        crtc: only.id,
    })
}

/// A disconnected output with a free CRTC, lit right of everything lit and
/// of every monitor One Screen turned off, which it lights again after.
fn spare(layout: &Layout, lit: &[&Crtc]) -> Option<Way> {
    // Not a CRTC One Screen turned off: it lights its monitor again after.
    let held = one_held();
    let free = |id: &randr::Crtc| {
        !held.iter().any(|h| h.0 == *id) && layout.crtcs.iter().any(|c| c.id == *id && !c.lit())
    };
    let (output, crtc) = layout
        .outputs
        .iter()
        .filter(|o| !o.connected && o.crtc == NONE)
        .find_map(|o| o.crtcs.iter().copied().find(free).map(|crtc| (o.id, crtc)))?;
    let x = lit
        .iter()
        .map(|c| c.x as i32 + c.width as i32)
        .chain(held.iter().map(|h| h.1))
        .max()
        .unwrap_or(0)
        .clamp(0, i16::MAX as i32) as i16;
    Some(Way::Spare { output, crtc, x })
}

/// Whether a screen can be made on `display`, and how, in a few words for
/// `doctor`; or why not, for the viewer's menu.
pub fn offer(display: Option<&str>) -> Result<String, String> {
    let server = connect(display).map_err(|e| format!("{e:#}"))?;
    let layout = read(&server).map_err(|e| format!("{e:#}"))?;
    let name = |id: randr::Output| {
        layout
            .outputs
            .iter()
            .find(|o| o.id == id)
            .map_or("its output", |o| o.name.as_str())
    };
    Ok(match way(&layout, false)? {
        Way::Resized { output, .. } => format!(
            "by giving {} a mode of the device's size (it is not a real monitor)",
            name(output)
        ),
        Way::Bare => "by sizing the X screen itself (no monitor is lit)".to_owned(),
        Way::Spare { output, .. } => format!(
            "by lighting the spare output {} beside the monitors",
            name(output)
        ),
    })
}

/// Why a made screen cannot be added beside the monitors of a computer
/// whose only screen it is.
pub const ONLY_SCREEN: &str = "it has no room for an added screen beside its monitors";

/// Which ways a screen made on `display` can join its desktop.
pub fn join_offers(display: Option<&str>) -> (Offer, Offer) {
    let found = connect(display)
        .and_then(|server| read(&server))
        .map_err(|e| format!("{e:#}"))
        .and_then(|layout| Ok((way(&layout, false)?, way(&layout, true)?)));
    match found {
        Ok((_, Way::Spare { .. })) => (Offer::Yes, Offer::Yes),
        Ok(_) => (Offer::Yes, Offer::No(ONLY_SCREEN.to_owned())),
        Err(why) => (Offer::No(why.clone()), Offer::No(why)),
    }
}

/// A 60 Hz mode of `width` by `height` with CVT's reduced blanking, which
/// is what a flat panel's port expects. A virtual server reads only the
/// size; a spare output's driver checks the rest.
fn timing(width: u16, height: u16, name_len: u16) -> randr::ModeInfo {
    const H_FRONT: u32 = 48;
    const H_SYNC: u32 = 32;
    const H_BLANK: u32 = 160;
    const V_FRONT: u32 = 3;
    const V_BACK_LEAST: u32 = 6;
    /// The least time the picture is blanked between frames, microseconds.
    const V_BLANK_LEAST: f64 = 460.0;
    let (w, h) = (width as u32, height as u32);
    // CVT's sync width names the picture's shape.
    let v_sync = match (w * 100) / h.max(1) {
        130..=135 => 4, // 4:3
        175..=180 => 5, // 16:9
        158..=162 => 6, // 16:10
        _ => 10,
    };
    let line = (1_000_000.0 / 60.0 - V_BLANK_LEAST) / h as f64;
    let blank = ((V_BLANK_LEAST / line) as u32 + 1).max(V_FRONT + v_sync + V_BACK_LEAST);
    let (h_total, v_total) = (w + H_BLANK, h + blank);
    // To the quarter megahertz below, as CVT has it.
    let clock = (h_total as u64 * v_total as u64 * 60) / 250_000 * 250_000;
    randr::ModeInfo {
        id: 0,
        width,
        height,
        dot_clock: clock as u32,
        hsync_start: (w + H_FRONT) as u16,
        hsync_end: (w + H_FRONT + H_SYNC) as u16,
        htotal: h_total as u16,
        hskew: 0,
        vsync_start: (h + V_FRONT) as u16,
        vsync_end: (h + V_FRONT + v_sync) as u16,
        vtotal: v_total as u16,
        name_len,
        mode_flags: randr::ModeFlag::HSYNC_POSITIVE | randr::ModeFlag::VSYNC_NEGATIVE,
    }
}

impl Server {
    /// A mode of this size on `output`, made if the server has none by
    /// its name (one left by a host that died is used again).
    fn mode(&self, output: randr::Output, size: (u16, u16)) -> anyhow::Result<randr::Mode> {
        let layout = read(self)?;
        let name = format!("fitted-{}x{}", size.0, size.1);
        let mode = match layout.modes.iter().find(|(n, _)| *n == name) {
            Some((_, mode)) => *mode,
            None => {
                self.conn
                    .randr_create_mode(
                        self.root,
                        timing(size.0, size.1, name.len() as u16),
                        name.as_bytes(),
                    )?
                    .reply()
                    .context("the X server would not take a new mode")?
                    .mode
            }
        };
        let has = layout
            .outputs
            .iter()
            .any(|o| o.id == output && o.modes.contains(&mode));
        if !has {
            self.conn
                .randr_add_output_mode(output, mode)?
                .check()
                .context("the output would not take the new mode")?;
        }
        Ok(mode)
    }

    fn forget_mode(&self, output: randr::Output, mode: randr::Mode) {
        let _ = self
            .conn
            .randr_delete_output_mode(output, mode)
            .map(|c| c.check());
        let _ = self.conn.randr_destroy_mode(mode).map(|c| c.check());
    }

    /// Forgets every mode made for a viewer that `output` still has.
    fn forget_fitted(&self, output: randr::Output) -> anyhow::Result<()> {
        let layout = read(self)?;
        let has = |mode: randr::Mode| {
            layout
                .outputs
                .iter()
                .any(|o| o.id == output && o.modes.contains(&mode))
        };
        for (name, mode) in &layout.modes {
            if name.starts_with("fitted-") && has(*mode) {
                self.forget_mode(output, *mode);
            }
        }
        Ok(())
    }

    fn set_root(&self, root: Root) -> anyhow::Result<()> {
        self.conn
            .randr_set_screen_size(self.root, root.width, root.height, root.mm.0, root.mm.1)?
            .check()
            .with_context(|| {
                format!(
                    "the X server would not make its screen {}x{}",
                    root.width, root.height
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn set_crtc(
        &self,
        crtc: randr::Crtc,
        at: (i16, i16),
        mode: randr::Mode,
        rotation: randr::Rotation,
        outputs: &[randr::Output],
    ) -> anyhow::Result<()> {
        let reply = self
            .conn
            .randr_set_crtc_config(
                crtc,
                CURRENT_TIME,
                CURRENT_TIME,
                at.0,
                at.1,
                mode,
                rotation,
                outputs,
            )?
            .reply()
            .context("the X server refused the new mode")?;
        if reply.status != randr::SetConfig::SUCCESS {
            bail!(
                "the X server did not set the new mode (status {:?})",
                reply.status
            );
        }
        Ok(())
    }

    /// Lights `output` with `mode` at `at`, with the root window going
    /// from `before` to `after`: it must hold every lit output all the
    /// way, so it first takes the larger of the two each way.
    fn light(
        &self,
        (output, crtc): (randr::Output, randr::Crtc),
        at: (i16, i16),
        mode: randr::Mode,
        rotation: randr::Rotation,
        before: Root,
        after: Root,
    ) -> anyhow::Result<()> {
        let both = Root {
            width: before.width.max(after.width),
            height: before.height.max(after.height),
            mm: after.mm,
        };
        if both != before {
            self.set_root(both)?;
        }
        self.set_crtc(crtc, at, mode, rotation, &[output])?;
        if both != after {
            self.set_root(after)?;
        }
        self.conn.flush()?;
        Ok(())
    }
}

/// The root window at `size`, with the millimeters that keep `like`'s
/// dots per inch.
fn root_of(size: (u16, u16), like: Root) -> Root {
    let mm = |px: u16, was_px: u16, was_mm: u32| {
        if was_px == 0 || was_mm == 0 {
            px as u32 * 254 / 960
        } else {
            px as u32 * was_mm / was_px as u32
        }
    };
    Root {
        width: size.0,
        height: size.1,
        mm: (
            mm(size.0, like.width, like.mm.0),
            mm(size.1, like.height, like.mm.1),
        ),
    }
}

/// How far right and down the CRTCs lit now reach, but `except`: what
/// the root window must hold of everything else while one screen made for
/// a device changes or goes (another device's may lie past it).
fn reach(layout: &Layout, except: Option<randr::Crtc>) -> (u16, u16) {
    layout
        .crtcs
        .iter()
        .filter(|c| c.lit() && Some(c.id) != except)
        .fold((0, 0), |(w, h), c| {
            (
                w.max(side(c.x.max(0) as u32 + c.width as u32)),
                h.max(side(c.y.max(0) as u32 + c.height as u32)),
            )
        })
}

/// `before` grown to hold what else is lit (`reach`): the root window a
/// screen going back leaves.
fn holding(before: Root, reach: (u16, u16)) -> Root {
    if reach.0 <= before.width && reach.1 <= before.height {
        before
    } else {
        root_of(
            (before.width.max(reach.0), before.height.max(reach.1)),
            before,
        )
    }
}

/// What was changed to make a screen: all it takes to change it back,
/// whatever size the screen has since been given.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum Made {
    Resized {
        output: randr::Output,
        crtc: randr::Crtc,
        at: (i16, i16),
        rotation: u16,
        /// The mode it had.
        was: randr::Mode,
    },
    Bare,
    Spare {
        output: randr::Output,
        crtc: randr::Crtc,
        x: i16,
    },
}

/// The way back from a made screen, which the watcher holds too.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Back {
    made: Made,
    /// The root window before.
    before: Root,
    /// The primary output before (0 for none), which a made screen that
    /// became the main one gives back.
    #[serde(default)]
    primary: randr::Output,
}

/// A screen made for a viewer, until dropped.
pub struct Fitted {
    server: Server,
    back: Back,
    /// The mode made for the viewer, where the screen has one.
    mode: randr::Mode,
    /// The RandR monitor that is the screen, which the capture shows.
    pub monitor: String,
    /// Whether that monitor is one more beside the computer's own, or
    /// (false) the computer's one screen at another size.
    pub extra: bool,
    /// The CRTC that lights it, which the privacy screen leaves alone.
    pub crtc: Option<randr::Crtc>,
    size: (u16, u16),
    guard: Option<Guard>,
}

fn side(v: u32) -> u16 {
    v.min(i16::MAX as u32) as u16
}

impl Fitted {
    /// Makes a screen of `fit`'s size on `display`: `beside` the monitors
    /// where it can be.
    pub fn make(display: Option<&str>, fit: Fit, beside: bool) -> anyhow::Result<Self> {
        let server = connect(display)?;
        let layout = read(&server)?;
        let size = (side(fit.width), side(fit.height));
        let before = layout.root;
        let name = |id: randr::Output| {
            layout
                .outputs
                .iter()
                .find(|o| o.id == id)
                .map(|o| o.name.clone())
                .unwrap_or_default()
        };
        let way = way(&layout, beside).map_err(|why| anyhow::anyhow!(why))?;
        let (made, monitor, extra, crtc) = match way {
            Way::Resized { output, crtc } => {
                let now = layout
                    .crtcs
                    .iter()
                    .find(|c| c.id == crtc)
                    .context("the output's CRTC went away")?;
                (
                    Made::Resized {
                        output,
                        crtc,
                        at: (now.x, now.y),
                        rotation: now.rotation.into(),
                        was: now.mode,
                    },
                    name(output),
                    false,
                    Some(crtc),
                )
            }
            Way::Bare => (Made::Bare, BARE_MONITOR.to_owned(), false, None),
            Way::Spare { output, crtc, x } => (
                Made::Spare { output, crtc, x },
                name(output),
                true,
                Some(crtc),
            ),
        };
        let primary = server
            .conn
            .randr_get_output_primary(server.root)?
            .reply()
            .map_or(NONE, |r| r.output);
        let back = Back {
            made,
            before,
            primary,
        };
        // The way back is in the watcher's hands before anything changes.
        // A step that fails below drops it, and it undoes what was done.
        let guard = Guard::arm(&Undo::X11Screen {
            display: server.display.clone(),
            back,
        })?;
        let mode = match made {
            Made::Resized {
                output,
                crtc,
                at,
                rotation,
                ..
            } => {
                let mode = server.mode(output, size)?;
                server.light(
                    (output, crtc),
                    at,
                    mode,
                    rotation.into(),
                    before,
                    root_of(size, before),
                )?;
                mode
            }
            Made::Bare => {
                server.set_root(root_of(size, before))?;
                server.define_monitor(size)?;
                NONE
            }
            Made::Spare { output, crtc, x } => {
                let mode = server.mode(output, size)?;
                let after = Root {
                    width: before.width.max(side(x as u32 + size.0 as u32)),
                    height: before.height.max(size.1),
                    mm: before.mm,
                };
                server
                    .light(
                        (output, crtc),
                        (x, 0),
                        mode,
                        randr::Rotation::ROTATE0,
                        before,
                        after,
                    )
                    .with_context(|| {
                        format!(
                            "the graphics driver would not light the spare output {}",
                            name(output)
                        )
                    })?;
                mode
            }
        };
        tracing::info!(
            "made a {}x{} screen for the viewer ({monitor})",
            size.0,
            size.1
        );
        Ok(Self {
            server,
            back,
            mode,
            monitor,
            extra,
            crtc,
            size,
            guard: Some(guard),
        })
    }

    /// Joins the desktop as its primary monitor, or beside it. A screen
    /// that is the computer's only one is its main one already.
    pub fn join(&mut self, how: Join) -> anyhow::Result<()> {
        let Made::Spare { output, .. } = self.back.made else {
            return Ok(());
        };
        let primary = match how {
            Join::Main => output,
            Join::Beside => self.back.primary,
        };
        self.server
            .conn
            .randr_set_output_primary(self.server.root, primary)?
            .check()
            .context("the X server would not change its primary monitor")?;
        self.server.conn.flush()?;
        Ok(())
    }

    /// Gives the screen another size: the viewer's display changed.
    pub fn resize(&mut self, fit: Fit) -> anyhow::Result<()> {
        let size = (side(fit.width), side(fit.height));
        if size == self.size {
            return Ok(());
        }
        let server = &self.server;
        let before = self.back.before;
        let now = read(server)?.root;
        match self.back.made {
            Made::Resized {
                output,
                crtc,
                at,
                rotation,
                ..
            } => {
                let next = server.mode(output, size)?;
                server.light(
                    (output, crtc),
                    at,
                    next,
                    rotation.into(),
                    now,
                    root_of(size, before),
                )?;
                server.forget_mode(output, self.mode);
                self.mode = next;
            }
            Made::Bare => {
                server.set_root(root_of(size, before))?;
                server.define_monitor(size)?;
            }
            Made::Spare { output, crtc, x } => {
                let next = server.mode(output, size)?;
                // As large as it was before, as this screen reaches now,
                // and as whatever else is lit (another device's screen,
                // made since) reaches.
                let others = holding(before, reach(&read(server)?, Some(crtc)));
                let after = Root {
                    width: others.width.max(side(x as u32 + size.0 as u32)),
                    height: others.height.max(size.1),
                    mm: before.mm,
                };
                server.light(
                    (output, crtc),
                    (x, 0),
                    next,
                    randr::Rotation::ROTATE0,
                    now,
                    after,
                )?;
                server.forget_mode(output, self.mode);
                self.mode = next;
            }
        }
        self.size = size;
        tracing::info!("the viewer's screen is now {}x{}", size.0, size.1);
        Ok(())
    }
}

impl Server {
    fn define_monitor(&self, size: (u16, u16)) -> anyhow::Result<()> {
        let name = self
            .conn
            .intern_atom(false, BARE_MONITOR.as_bytes())?
            .reply()?
            .atom;
        let root = root_of(
            size,
            Root {
                width: 0,
                height: 0,
                mm: (0, 0),
            },
        );
        self.conn
            .randr_set_monitor(
                self.root,
                randr::MonitorInfo {
                    name,
                    primary: true,
                    automatic: false,
                    x: 0,
                    y: 0,
                    width: size.0,
                    height: size.1,
                    width_in_millimeters: root.mm.0,
                    height_in_millimeters: root.mm.1,
                    outputs: Vec::new(),
                },
            )?
            .check()
            .context("the X server would not define a monitor over its screen")?;
        self.conn.flush()?;
        Ok(())
    }
}

impl Drop for Fitted {
    fn drop(&mut self) {
        match put_back(&self.server, &self.back) {
            Ok(()) => {
                tracing::info!("the screen made for the viewer is gone");
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher still holds the way back, and takes it when its
            // pipe closes, just below.
            Err(e) => tracing::warn!("could not put the screen back as it was: {e:#}"),
        }
    }
}

/// Undoes a made screen. Safe to run on a server where it is half made or
/// already undone, and the modes go by name: the screen may have been
/// resized since the watcher was told of it.
fn put_back(server: &Server, back: &Back) -> anyhow::Result<()> {
    let now = read(server)?.root;
    match back.made {
        Made::Resized {
            output,
            crtc,
            at,
            rotation,
            was,
        } => {
            server.light((output, crtc), at, was, rotation.into(), now, back.before)?;
            server.forget_fitted(output)?;
        }
        Made::Bare => {
            let name = server
                .conn
                .intern_atom(false, BARE_MONITOR.as_bytes())?
                .reply()?
                .atom;
            let _ = server.conn.randr_delete_monitor(server.root, name)?.check();
            server.set_root(back.before)?;
        }
        Made::Spare { output, crtc, .. } => {
            let _ = server
                .conn
                .randr_set_output_primary(server.root, back.primary)
                .map(|c| c.check());
            server.set_crtc(crtc, (0, 0), NONE, randr::Rotation::ROTATE0, &[])?;
            server.forget_fitted(output)?;
            // Another device's screen, made since, may lie past where the
            // root window ended before: it keeps its place.
            server.set_root(holding(back.before, reach(&read(server)?, None)))?;
        }
    }
    server.conn.flush()?;
    Ok(())
}

/// Why One Screen cannot be had where the monitors the server lists are
/// not outputs of their own: parts of one screen (a virtual server's
/// `--setmonitor` monitors), which cannot be turned off one at a time.
pub const ONE_PARTS: &str =
    "its monitors are parts of one screen here, so none can be turned off alone";

/// The CRTCs One Screen turned off, and the column right of each: a screen
/// made meanwhile neither takes one nor goes where one lights its monitor
/// again when One Screen ends.
static ONE_HELD: std::sync::Mutex<Vec<(randr::Crtc, i32)>> = std::sync::Mutex::new(Vec::new());

fn one_held() -> Vec<(randr::Crtc, i32)> {
    ONE_HELD.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn held_by_one(crtcs: Vec<(randr::Crtc, i32)>) {
    *ONE_HELD.lock().unwrap_or_else(|e| e.into_inner()) = crtcs;
}

/// Whether One Screen can be had on `display`, with `monitors` (by id,
/// those of the computer's own the capture lists): each must be an output
/// of its own, lit, for the others to go off.
pub fn one_offer(display: Option<&str>, monitors: &[String]) -> Offer {
    let read = connect(display).and_then(|server| read(&server));
    let Ok(layout) = read else {
        // Said when it is asked for, if it is still so.
        return Offer::Yes;
    };
    let lit = |name: &str| {
        layout
            .outputs
            .iter()
            .any(|o| o.name == name && o.crtc != NONE)
    };
    if monitors.len() > 1 && !monitors.iter().all(|m| lit(m)) {
        Offer::No(ONE_PARTS.to_owned())
    } else {
        Offer::Yes
    }
}

/// One CRTC as it was before One Screen, to be set back so.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedCrtc {
    id: randr::Crtc,
    at: (i16, i16),
    mode: randr::Mode,
    rotation: u16,
    outputs: Vec<randr::Output>,
}

/// What One Screen changed on an X server: every CRTC lit before, the root
/// window and the primary output, as they were.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OneBack {
    crtcs: Vec<SavedCrtc>,
    before: Root,
    primary: randr::Output,
}

/// One Screen on X11, until dropped.
pub struct One {
    display: Option<String>,
    back: OneBack,
    guard: Option<Guard>,
}

impl Drop for One {
    fn drop(&mut self) {
        match restore_one(&self.display, &self.back) {
            Ok(()) => {
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher still holds the way back, and takes it now.
            Err(e) => tracing::warn!("could not put the monitors back here: {e:#}"),
        }
    }
}

/// One Screen (`crate::display::one`) on `display`: every CRTC but the one
/// lighting the output `keep` turned off, and that one left where it is,
/// with its windows (in the mode nearest `sized`'s shape when asked and
/// there is one), until dropped. The desktop's window manager moves the
/// windows of the monitors that went off, as it does for a monitor
/// unplugged; the root window keeps its size, so nothing is cut off.
pub fn one_screen(
    display: Option<&str>,
    keep: &str,
    sized: Option<(u32, u32)>,
) -> anyhow::Result<(One, Option<super::one::Sized>)> {
    use super::one::Why;
    use super::one::{Mode, nearest_mode};
    let server = connect(display)?;
    let layout = read(&server)?;
    let output = layout
        .outputs
        .iter()
        .find(|o| o.name == keep && o.crtc != NONE)
        .with_context(|| format!("no lit output of the X server is {keep}"))
        .context(Why(ONE_PARTS.to_owned()))?;
    let kept = layout
        .crtcs
        .iter()
        .find(|c| c.id == output.crtc && c.lit())
        .with_context(|| format!("{keep} is not lit"))
        .context(Why("that monitor is off".to_owned()))?;
    // A screen made for a device (another device's second screen) is not
    // the computer's to turn off, and is not lit again after: it may be
    // gone by then.
    let made = super::made::ids();
    let theirs = |c: &Crtc| {
        c.outputs.iter().any(|o| {
            layout
                .outputs
                .iter()
                .any(|out| out.id == *o && made.contains(&out.name))
        })
    };
    let primary = server
        .conn
        .randr_get_output_primary(server.root)?
        .reply()
        .map_or(NONE, |r| r.output);
    let back = OneBack {
        crtcs: layout
            .crtcs
            .iter()
            .filter(|c| c.lit() && !theirs(c))
            .map(|c| SavedCrtc {
                id: c.id,
                at: (c.x, c.y),
                mode: c.mode,
                rotation: u16::from(c.rotation),
                outputs: c.outputs.clone(),
            })
            .collect(),
        before: layout.root,
        primary,
    };
    // A CRTC turned a quarter shows its mode the other way round.
    let side = kept
        .rotation
        .intersects(randr::Rotation::ROTATE90 | randr::Rotation::ROTATE270);
    let size_of = |mode: randr::Mode| {
        layout
            .sizes
            .iter()
            .find(|(m, ..)| *m == mode)
            .map(|&(_, w, h)| if side { (h, w) } else { (w, h) })
    };
    let mut mode = kept.mode;
    let sized = sized.map(|viewer| {
        let modes: Vec<Mode<randr::Mode>> = output
            .modes
            .iter()
            .filter_map(|&m| {
                let (w, h) = size_of(m)?;
                Some(Mode {
                    id: m,
                    width: w as u32,
                    height: h as u32,
                })
            })
            .collect();
        let now = (kept.width as u32, kept.height as u32);
        match nearest_mode(&modes, now, viewer) {
            Ok(chosen) => {
                mode = chosen.id;
                Ok((chosen.width, chosen.height))
            }
            Err(why) => Err(why.to_owned()),
        }
    });
    let size = size_of(mode).unwrap_or((kept.width, kept.height));
    let undo = Undo::X11One {
        display: server.display.clone(),
        back: back.clone(),
    };
    let guard = Some(Guard::arm(&undo).context(Why(super::one::SAFETY_NET.to_owned()))?);
    // Kept from screens made meanwhile, so each lights its monitor again.
    held_by_one(
        layout
            .crtcs
            .iter()
            .filter(|c| c.lit() && c.id != kept.id && !theirs(c))
            .map(|c| (c.id, c.x as i32 + c.width as i32))
            .collect(),
    );
    let one = One {
        display: server.display.clone(),
        back,
        guard,
    };
    // The others off, then the kept one in its new mode where it is, the
    // root grown first if that mode reaches past it.
    for crtc in layout
        .crtcs
        .iter()
        .filter(|c| c.lit() && c.id != kept.id && !theirs(c))
    {
        server.set_crtc(crtc.id, (0, 0), NONE, randr::Rotation::ROTATE0, &[])?;
    }
    if mode != kept.mode {
        let reach = (
            (kept.x.max(0) as u32 + size.0 as u32).min(u16::MAX as u32) as u16,
            (kept.y.max(0) as u32 + size.1 as u32).min(u16::MAX as u32) as u16,
        );
        if reach.0 > layout.root.width || reach.1 > layout.root.height {
            server.set_root(root_of(
                (
                    reach.0.max(layout.root.width),
                    reach.1.max(layout.root.height),
                ),
                layout.root,
            ))?;
        }
        server.set_crtc(
            kept.id,
            (kept.x, kept.y),
            mode,
            kept.rotation,
            &kept.outputs,
        )?;
    }
    server
        .conn
        .randr_set_output_primary(server.root, output.id)?
        .check()?;
    server.conn.flush()?;
    Ok((one, sized))
}

/// Puts back what One Screen changed on `display`: the watcher's job too.
pub fn restore_one(display: &Option<String>, back: &OneBack) -> anyhow::Result<()> {
    let server = connect(display.as_deref())?;
    let now = read(&server)?.root;
    let both = Root {
        width: now.width.max(back.before.width),
        height: now.height.max(back.before.height),
        mm: back.before.mm,
    };
    server.set_root(both)?;
    let mut first = None;
    for crtc in &back.crtcs {
        if let Err(e) = server.set_crtc(
            crtc.id,
            crtc.at,
            crtc.mode,
            randr::Rotation::from(crtc.rotation),
            &crtc.outputs,
        ) {
            first.get_or_insert(e);
        }
    }
    // A screen made for a device meanwhile keeps its place.
    server.set_root(holding(back.before, reach(&read(&server)?, None)))?;
    let _ = server
        .conn
        .randr_set_output_primary(server.root, back.primary)
        .map(|c| c.check());
    server.conn.flush()?;
    held_by_one(Vec::new());
    first.map_or(Ok(()), Err)
}

/// Takes a made screen away on `display`: the watcher's job.
pub fn restore_screen(display: &Option<String>, back: &Back) -> anyhow::Result<()> {
    put_back(&connect(display.as_deref())?, back)
}

/// One CRTC's brightness table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Table {
    pub crtc: u32,
    pub red: Vec<u16>,
    pub green: Vec<u16>,
    pub blue: Vec<u16>,
}

/// The lit CRTCs that have a brightness table, but for `except`.
fn blankable(server: &Server, except: Option<randr::Crtc>) -> anyhow::Result<Vec<(u32, u16)>> {
    let mut out = Vec::new();
    for crtc in read(server)?.crtcs {
        if !crtc.lit() || Some(crtc.id) == except {
            continue;
        }
        let size = server
            .conn
            .randr_get_crtc_gamma_size(crtc.id)?
            .reply()
            .map_or(0, |r| r.size);
        if size > 0 {
            out.push((crtc.id, size));
        }
    }
    Ok(out)
}

/// Whether `display` has a monitor of its own to blank.
pub fn can_blank(display: Option<&str>, except: Option<randr::Crtc>) -> Result<(), String> {
    let found = connect(display)
        .and_then(|server| blankable(&server, except))
        .map_err(|e| format!("{e:#}"))?;
    if found.is_empty() {
        return Err(match except {
            Some(_) => "the screen made for you is the only one it has, so there is no monitor \
                        to blank"
                .to_owned(),
            None => "it has no monitor whose brightness its X server can set".to_owned(),
        });
    }
    Ok(())
}

/// Monitors blanked, until dropped.
pub struct Blanked {
    server: Server,
    tables: Vec<Table>,
    guard: Option<Guard>,
    checked: Instant,
}

/// Blanks every lit output of `display` but the one `except` lights.
pub fn blank(display: Option<&str>, except: Option<randr::Crtc>) -> anyhow::Result<Blanked> {
    let server = connect(display)?;
    let mut tables = Vec::new();
    for (crtc, size) in blankable(&server, except)? {
        let was = server.conn.randr_get_crtc_gamma(crtc)?.reply()?;
        // A table that is already black is one a host left behind when it
        // died unwatched: what to put back is then a plain ramp.
        let dark = |t: &[u16]| t.iter().all(|&v| v == 0);
        let (red, green, blue) = if dark(&was.red) && dark(&was.green) && dark(&was.blue) {
            let ramp: Vec<u16> = (0..size as u32)
                .map(|i| (i * 65535 / (size as u32 - 1).max(1)) as u16)
                .collect();
            (ramp.clone(), ramp.clone(), ramp)
        } else {
            (was.red, was.green, was.blue)
        };
        tables.push(Table {
            crtc,
            red,
            green,
            blue,
        });
    }
    if tables.is_empty() {
        bail!("there is no monitor to blank");
    }
    // The way back is in the watcher's hands before anything goes dark.
    let guard = Guard::arm(&Undo::X11Gamma {
        display: server.display.clone(),
        tables: tables.clone(),
    })?;
    let blanked = Blanked {
        server,
        tables,
        guard: Some(guard),
        checked: Instant::now(),
    };
    blanked.darken()?;
    tracing::info!(
        "the privacy screen is on: {} blanked",
        pace_protocol::text::count(blanked.tables.len(), "monitor")
    );
    Ok(blanked)
}

impl Blanked {
    fn darken(&self) -> anyhow::Result<()> {
        for table in &self.tables {
            let zeros = vec![0u16; table.red.len()];
            self.server
                .conn
                .randr_set_crtc_gamma(table.crtc, &zeros, &zeros, &zeros)?
                .check()
                .context("the X server would not set the monitor's brightness")?;
        }
        self.server.conn.flush()?;
        Ok(())
    }

    /// Blanks again what something else lit meanwhile (a night-light tool
    /// writes the same table, and a new mode resets it). Looks once a
    /// second at most.
    pub fn keep(&mut self) {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        let lit = self.tables.iter().any(|table| {
            self.server
                .conn
                .randr_get_crtc_gamma(table.crtc)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some_and(|now| {
                    now.red
                        .iter()
                        .chain(&now.green)
                        .chain(&now.blue)
                        .any(|&v| v != 0)
                })
        });
        if lit && let Err(e) = self.darken() {
            tracing::warn!("the privacy screen could not blank a monitor again: {e:#}");
        }
    }
}

impl Drop for Blanked {
    fn drop(&mut self) {
        match restore(&self.server, &self.tables) {
            Ok(()) => {
                tracing::info!("the privacy screen is off: the monitors show again");
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            // The watcher still holds the way back, and takes it when its
            // pipe closes, just below.
            Err(e) => tracing::warn!("could not light the monitors again here: {e:#}"),
        }
    }
}

fn restore(server: &Server, tables: &[Table]) -> anyhow::Result<()> {
    for table in tables {
        server
            .conn
            .randr_set_crtc_gamma(table.crtc, &table.red, &table.green, &table.blue)?
            .check()?;
    }
    server.conn.flush()?;
    Ok(())
}

/// Puts brightness tables back on `display`: the watcher's job.
pub fn restore_tables(display: &Option<String>, tables: &[Table]) -> anyhow::Result<()> {
    restore(&connect(display.as_deref())?, tables)
}
