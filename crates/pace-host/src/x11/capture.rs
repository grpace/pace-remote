//! X11 screen capture through MIT-SHM, woken by XDamage.
//!
//! The X server copies pixels into a shared memory segment, so a grab
//! costs one copy on the server and none over the socket. Damage events
//! say when something changed, which lets the host capture the moment a
//! change lands instead of on a fixed timer, and the damage region says
//! where, so only that rectangle is copied.
//!
//! A RandR change of resolution resizes the root window, which the X
//! server reports as a `ConfigureNotify` on it. The capture notes it while
//! waiting for a change, and `resize` then reads the root window's new size
//! and remaps the shared memory to match.
//!
//! The capture shows one RandR monitor (a rectangle of the root window,
//! `xrandr --listmonitors`) or every monitor as one picture: the smallest
//! rectangle of the root window holding them all, with whatever the root
//! window holds between monitors of different sizes blackened (it is no
//! monitor's, and may hold parts of windows). When that picture is larger
//! than the encoders take, or than the viewer's screen, it is scaled down
//! on the CPU (`crate::composite`), only where it changed. RandR's notifications, and the root window's `ConfigureNotify`
//! (which the server also sends when a monitor is defined or deleted with
//! `xrandr --setmonitor`), make it read the monitors again; when the one
//! shown moved, changed size or went away, that is a resize, and a monitor
//! that went away gives way to the primary one, which stays shown when it
//! comes back.
//!
//! A viewer that asks for a screen of its own size (`Shown::Fitted`) gets
//! one made through RandR (`crate::display::x11`), which this capture then
//! shows like any other monitor; and the privacy screen blanks the
//! computer's own monitors there while the root window is read as before.

use crate::{
    composite::{self, Composite, Pixels},
    display::{self, ViewerScreen, x11 as screens},
    platform::{DesktopArea, Grab, Monitor, Monitors, Piece, Rect, Screen, ScreenCapture, Shown},
};
use anyhow::{Context, bail};
use pace_protocol::monitor::{Area, Join, Offer, Privacy};
use std::{os::fd::AsRawFd, time::Instant};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        damage::{self, ConnectionExt as _},
        randr::{self, ConnectionExt as _},
        shm::{self, ConnectionExt as _},
        xfixes::{self, ConnectionExt as _},
        xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, ImageFormat},
    },
    rust_connection::RustConnection,
};

pub struct X11Capture {
    conn: RustConnection,
    root: u32,
    /// The root window's size, made even.
    root_size: (u16, u16),
    /// What is captured: a rectangle of the root window, even-sized.
    source: Rect,
    width: u16,
    height: u16,
    /// The monitors as last read, what is shown and what was asked for.
    monitors: Vec<Monitor>,
    shown: Shown,
    wanted: Shown,
    /// Whether the server has RandR 1.5, which lists monitors.
    randr: bool,
    /// The monitors may have changed: read them again before the next wait.
    recheck: bool,
    epoch: u32,
    seg: shm::Seg,
    damage: damage::Damage,
    /// Receives the accumulated damage each time it is cleared.
    region: xfixes::Region,
    addr: *mut u8,
    len: usize,
    /// The root window changed size and `resize` has not yet followed.
    resized: bool,
    /// The viewer's screen (or less, for the network), which every monitor
    /// as one picture is fitted within.
    limit: Option<(u32, u32)>,
    /// Showing every monitor: the parts of `source` no monitor covers, in
    /// its own coordinates, which are blackened.
    gaps: Vec<Rect>,
    /// Showing every monitor scaled down: the smaller picture the encoder
    /// reads, drawn from the shared memory.
    scaled: Option<Composite>,
    /// The display's name, for what changes its screens.
    display: Option<String>,
    /// The viewer's own screen, once it said.
    viewer: Option<ViewerScreen>,
    /// Whether a screen can be made for the viewer here, or why not.
    can_fit: Offer,
    /// One Screen: what it turned off, put back first as this is dropped
    /// (before the privacy screen's tables and the made screen).
    one: display::one::Keeper,
    /// The privacy screen: whether the viewer wants it, the monitors
    /// blanked for it (shown again when dropped, so before `fitted` goes),
    /// and why they could not be.
    private: bool,
    blanked: Option<screens::Blanked>,
    not_blanked: Option<String>,
    /// The screen made for the viewer, while it is shown.
    fitted: Option<screens::Fitted>,
    /// How it joins the desktop.
    joins: display::join::Joins,
    /// An AI agent's mark on this display, put back over in every grab
    /// (`crate::overlay::x11`).
    marks: crate::overlay::x11::Under,
    /// The pointer, while the picture carries it (`draw_pointer`).
    pointer: Option<InPicture>,
}

/// The pointer as the picture carries it on X11.
struct InPicture {
    /// Its image, its top left corner in the root window's pixels, and its
    /// hot spot.
    image: Option<composite::Pointer>,
    hot: (i32, i32),
    /// Its image is to be read again (a `CursorNotify`, or none yet).
    stale: bool,
    /// What it covered and covers now, in the picture's pixels, owed to
    /// the next grab.
    owed: Option<Rect>,
}

/// The part of the picture `p` covers, in the picture's pixels, for a
/// picture of `frame` (its place in the root window, then its size).
fn pointer_box(frame: (u32, u32, u16, u16), p: &composite::Pointer) -> Option<Rect> {
    let (sx, sy) = (frame.0 as i32, frame.1 as i32);
    let (w, h) = (frame.2 as i32, frame.3 as i32);
    let x0 = (p.x - sx).clamp(0, w);
    let y0 = (p.y - sy).clamp(0, h);
    let x1 = (p.x + p.width as i32 - sx).clamp(0, w);
    let y1 = (p.y + p.height as i32 - sy).clamp(0, h);
    (x1 > x0 && y1 > y0).then(|| Rect {
        x: x0 as u32,
        y: y0 as u32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    })
}

/// How often the pointer's place is asked while the picture carries it:
/// X says nothing when it only moves.
const POINTER_EVERY: std::time::Duration = std::time::Duration::from_millis(4);

// SAFETY: the shared mapping is owned by this struct alone and is only read
// through `&mut self` (grab) while the X server writes it during that call.
unsafe impl Send for X11Capture {}

impl X11Capture {
    /// Connects to `display` (or `$DISPLAY`) and prepares to grab its root
    /// window.
    pub fn open(display: Option<&str>) -> anyhow::Result<Self> {
        if display.is_none() && std::env::var_os("DISPLAY").is_none() {
            bail!(
                "nobody is signed in to a desktop on this computer, so there's no screen to \
                 share. Sign in there, or turn on Keep Sharing at the Sign-In and Lock Screen"
            );
        }
        let (conn, screen_num) = RustConnection::connect(display).with_context(|| {
            format!(
                "cannot connect to X display {} (is it running?)",
                display.unwrap_or("$DISPLAY")
            )
        })?;
        let screen = &conn.setup().roots[screen_num];
        let (root, depth) = (screen.root, screen.root_depth);
        // H.264 4:2:0 needs even dimensions; a trailing odd row or column is
        // left out.
        let width = screen.width_in_pixels & !1;
        let height = screen.height_in_pixels & !1;
        // The whole root window until something else is asked for, as
        // before monitors could be chosen.
        let source = Rect {
            x: 0,
            y: 0,
            width: width as u32,
            height: height as u32,
        };
        let bpp = conn
            .setup()
            .pixmap_formats
            .iter()
            .find(|f| f.depth == depth)
            .map(|f| f.bits_per_pixel);
        if !(depth == 24 || depth == 32) || bpp != Some(32) {
            bail!("unsupported X screen format: depth {depth}, {bpp:?} bits per pixel");
        }

        conn.shm_query_version()?
            .reply()
            .context("the X server has no MIT-SHM extension (is it a remote display?)")?;
        conn.damage_query_version(1, 1)?
            .reply()
            .context("the X server has no DAMAGE extension")?;
        conn.xfixes_query_version(5, 0)?
            .reply()
            .context("the X server has no XFIXES extension")?;

        let (seg, addr, len) = map_shared(&conn, width, height)?;

        let damage = conn.generate_id()?;
        conn.damage_create(damage, root, damage::ReportLevel::NON_EMPTY)?
            .check()
            .context("cannot watch the screen for changes")?;
        let region = conn.generate_id()?;
        conn.xfixes_create_region(region, &[])?
            .check()
            .context("cannot track where the screen changes")?;
        // A change of resolution resizes the root window.
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::STRUCTURE_NOTIFY | crate::overlay::x11::root_events()),
        )?
        .check()
        .context("cannot watch the screen for changes of size")?;
        let marks = crate::overlay::x11::Under::new(&conn, root);
        // RandR 1.5 lists monitors; without it the root window is the one
        // screen there is.
        let randr = conn
            .randr_query_version(1, 5)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|v| (v.major_version, v.minor_version) >= (1, 5));
        if randr {
            conn.randr_select_input(
                root,
                randr::NotifyMask::SCREEN_CHANGE
                    | randr::NotifyMask::CRTC_CHANGE
                    | randr::NotifyMask::OUTPUT_CHANGE,
            )?
            .check()
            .context("cannot watch the monitors for changes")?;
        }

        let mut capture = Self {
            conn,
            root,
            root_size: (width, height),
            source,
            width,
            height,
            monitors: Vec::new(),
            shown: Shown::All,
            wanted: Shown::All,
            randr,
            recheck: false,
            epoch: 0,
            seg,
            damage,
            region,
            addr,
            len,
            resized: false,
            limit: None,
            gaps: Vec::new(),
            scaled: None,
            display: display.map(str::to_owned),
            viewer: None,
            can_fit: match screens::offer(display) {
                Ok(_) => Offer::Yes,
                Err(why) => Offer::No(why),
            },
            private: false,
            one: display::one::Keeper::new(Offer::Yes),
            blanked: None,
            not_blanked: None,
            fitted: None,
            joins: Default::default(),
            marks,
            pointer: None,
        };
        // The monitors, and every one of them as one picture (made to fit
        // the encoders, with what lies between them blackened).
        capture.resize()?;
        capture.offer_one();
        Ok(capture)
    }

    /// Says whether One Screen can be had with the monitors as they are
    /// now (`screens::one_offer`): the computer's own, not screens made
    /// for devices.
    fn offer_one(&mut self) {
        let made = display::made::ids();
        let own: Vec<String> = self
            .monitors
            .iter()
            .filter(|m| !made.contains(&m.id))
            .filter(|m| self.fitted.as_ref().is_none_or(|f| f.monitor != m.id))
            .map(|m| m.id.clone())
            .collect();
        self.one
            .offer(screens::one_offer(self.display.as_deref(), &own));
    }

    /// The monitors as the server lists them now, in its order. A server
    /// without RandR 1.5 has none to list.
    fn read_monitors(&self) -> anyhow::Result<Vec<Monitor>> {
        if !self.randr {
            return Ok(Vec::new());
        }
        monitors_of(&self.conn, self.root)
    }

    /// The list `resolve` works on: the monitors, and whether the whole
    /// root window can be shown, which on X11 it always can.
    fn listed(&self) -> Monitors {
        Monitors {
            one_screen: None,
            monitors: self.monitors.clone(),
            shown: self.shown.clone(),
            all: true,
            chosen_on_host: false,
            all_size: None,
            added: None,
            join: None,
            fitted: Some(self.can_fit.clone()),
            privacy: None,
            withheld: None,
            only_screen: false,
        }
    }

    /// The privacy screen as the viewer hears of it.
    fn privacy(&self) -> Privacy {
        let made = self.fitted.as_ref().and_then(|f| f.crtc);
        Privacy {
            on: self.blanked.is_some(),
            can: match (&self.blanked, &self.not_blanked) {
                (Some(_), _) => Offer::Yes,
                (None, Some(why)) => Offer::No(why.clone()),
                (None, None) => match screens::can_blank(self.display.as_deref(), made) {
                    Ok(()) => Offer::Yes,
                    Err(why) => Offer::No(why),
                },
            },
        }
    }

    /// Blanks the computer's own monitors, or shows them again, as the
    /// viewer last asked and for the screens as they are now: the screen
    /// made for the viewer is never one of them.
    fn apply_privacy(&mut self) {
        // What was blanked shows again first: which monitors are the
        // computer's own may have changed.
        self.blanked = None;
        self.not_blanked = None;
        if self.private {
            let made = self.fitted.as_ref().and_then(|f| f.crtc);
            match screens::blank(self.display.as_deref(), made) {
                Ok(blanked) => self.blanked = Some(blanked),
                Err(e) => {
                    tracing::warn!("the privacy screen stays off: {e:#}");
                    self.not_blanked =
                        Some(match screens::can_blank(self.display.as_deref(), made) {
                            Err(why) => why,
                            Ok(()) => format!("{e:#}"),
                        });
                }
            }
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Makes the viewer a screen of its own size. Says why not, for the
    /// viewer's menu.
    fn make_fitted(&mut self) -> Result<(), String> {
        let viewer = self
            .viewer
            .ok_or("the viewer did not say how large its own screen is")?;
        // X11 has one scale for the whole desktop, so the screen is made
        // smaller by the viewer's instead (`display::plan`).
        let fit = display::plan(viewer, false);
        // Read before it is made: a spare output is no longer spare after.
        let (main, beside) = screens::join_offers(self.display.as_deref());
        display::forced_failure(false).map_err(|e| format!("{e:#}"))?;
        // Asked for beside the monitors where there is no room: nothing of
        // the computer's own is resized or replaced for it.
        if let Some(why) = self.joins.refused(&beside) {
            return Err(why);
        }
        let display = self.display.clone();
        let how = self.joins.settle(self.private, &main, &beside, || {
            display::join::read_x11(display.as_deref())
        });
        // The pretense holds a screen back until it is asked for as the
        // main one, whatever this server would have settled on (an Xvnc
        // has no way to put one beside its screen).
        if display::pretend_only()
            && (how == Join::Beside || self.joins.asked() != Some(Join::Main))
        {
            return Err(display::ONLY_SCREEN.to_owned());
        }
        let mut made = screens::Fitted::make(self.display.as_deref(), fit, how == Join::Beside)
            .map_err(|e| format!("{e:#}"))?;
        let joined = made.join(how);
        self.joins.did(how, joined);
        self.fitted = Some(made);
        Ok(())
    }

    /// Which ways a made screen joins the desktop here.
    fn join_offers(&self) -> (Offer, Offer) {
        match &self.fitted {
            Some(made) if made.extra => (Offer::Yes, Offer::Yes),
            Some(_) => (Offer::Yes, Offer::No(screens::ONLY_SCREEN.to_owned())),
            None => screens::join_offers(self.display.as_deref()),
        }
    }

    /// Every monitor as one picture: the box holding them, or the root
    /// window when RandR lists none.
    fn desktop(&self) -> Area {
        if self.monitors.is_empty() {
            Area {
                x: 0,
                y: 0,
                width: self.root_size.0 as u32,
                height: self.root_size.1 as u32,
            }
        } else {
            Area::bounding(self.monitors.iter().map(Monitor::area))
        }
    }

    /// The part of the root window `shown` is, clipped to it and made
    /// even, or `None` for a monitor not there or off the screen.
    fn source_for(&self, shown: &Shown) -> Option<Rect> {
        let (rw, rh) = (self.root_size.0 as i32, self.root_size.1 as i32);
        let (x, y, w, h) = match shown {
            Shown::All => {
                let d = self.desktop();
                (d.x, d.y, d.width as i32, d.height as i32)
            }
            Shown::Monitor(id) => {
                let m = self.monitors.iter().find(|m| &m.id == id)?;
                (m.x, m.y, m.width as i32, m.height as i32)
            }
            Shown::Fitted => {
                let made = self.fitted.as_ref()?;
                match self.monitors.iter().find(|m| m.id == made.monitor) {
                    Some(m) => (m.x, m.y, m.width as i32, m.height as i32),
                    // The computer's one screen at another size, which
                    // monitors the server still lists over it (a virtual
                    // server's own) do not name: the whole of it.
                    None if !made.extra => (0, 0, rw, rh),
                    None => return None,
                }
            }
        };
        let (left, top) = (x.clamp(0, rw), y.clamp(0, rh));
        let (right, bottom) = ((x + w).clamp(0, rw), (y + h).clamp(0, rh));
        let (w, h) = ((right - left) & !1, (bottom - top) & !1);
        (w >= 2 && h >= 2).then_some(Rect {
            x: left as u32,
            y: top as u32,
            width: w as u32,
            height: h as u32,
        })
    }

    /// Reads the monitors again after the server said something changed.
    /// A change to the one shown (or the screen's size) is a resize.
    fn recheck_monitors(&mut self) -> anyhow::Result<()> {
        self.recheck = false;
        let monitors = self.read_monitors()?;
        if monitors != self.monitors {
            self.monitors = monitors;
            self.offer_one();
            self.epoch = self.epoch.wrapping_add(1);
        }
        let shown = self.listed().resolve(&self.wanted);
        if shown != self.shown || self.source_for(&shown) != Some(self.source) {
            self.resized = true;
        }
        Ok(())
    }

    /// The root window's size now, made even, and whether it differs from
    /// what is captured.
    fn read_root_size(&mut self) -> anyhow::Result<(u16, u16)> {
        let geometry = self
            .conn
            .get_geometry(self.root)?
            .reply()
            .context("the X server would not say the screen's size")?;
        let size = (geometry.width & !1, geometry.height & !1);
        if size != self.root_size {
            self.resized = true;
        }
        Ok(size)
    }

    /// Fetches `rect` into the shared memory. A grab of a rectangle the
    /// screen no longer holds fails; if the screen shrank, that is noted
    /// as a resize and the stale memory is left for the caller to drop.
    fn fetch(&mut self, rect: Rect) -> anyhow::Result<()> {
        let fetched = self
            .conn
            .shm_get_image(
                self.root,
                (self.source.x + rect.x) as i16,
                (self.source.y + rect.y) as i16,
                rect.width as u16,
                rect.height as u16,
                !0,
                ImageFormat::Z_PIXMAP.into(),
                self.seg,
                0,
            )
            .map_err(anyhow::Error::from)
            .and_then(|cookie| cookie.reply().map_err(anyhow::Error::from));
        match fetched {
            Ok(_) => {
                if let Some(p) = self.pointer.as_ref().and_then(|p| p.image.as_ref()) {
                    let stride = rect.width as usize * 4;
                    // SAFETY: as below.
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(self.addr, stride * rect.height as usize)
                    };
                    let at = Rect {
                        x: self.source.x + rect.x,
                        y: self.source.y + rect.y,
                        ..rect
                    };
                    composite::blend_pointer(pixels, stride, at, p);
                }
                if self.marks.any() {
                    let stride = rect.width as usize * 4;
                    // SAFETY: as below.
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(self.addr, stride * rect.height as usize)
                    };
                    self.marks.cover(
                        pixels,
                        stride,
                        (
                            (self.source.x + rect.x) as i32,
                            (self.source.y + rect.y) as i32,
                            rect.width as i32,
                            rect.height as i32,
                        ),
                    );
                }
                if !self.gaps.is_empty() {
                    let stride = rect.width as usize * 4;
                    // SAFETY: the mapping is `len` bytes, which holds any
                    // rectangle of the source; the server finished writing
                    // it before replying, and `&mut self` is held.
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(self.addr, stride * rect.height as usize)
                    };
                    composite::blacken(pixels, stride, rect, &self.gaps);
                }
                Ok(())
            }
            Err(e) => {
                if matches!(
                    e.downcast_ref::<x11rb::errors::ReplyError>(),
                    Some(x11rb::errors::ReplyError::X11Error(_))
                ) && self.read_root_size().is_ok()
                    && self.resized
                {
                    return Ok(());
                }
                Err(e.context("the X server refused the screen grab"))
            }
        }
    }

    /// The part of the picture a pointer image covers, in its pixels.
    fn pointer_box(&self, p: &composite::Pointer) -> Option<Rect> {
        pointer_box((self.source.x, self.source.y, self.width, self.height), p)
    }

    /// Looks at the pointer, for a picture that carries it: its image when
    /// X said it changed, and its place. Returns whether it moved or
    /// changed, which is then owed to the next grab.
    fn note_pointer(&mut self) -> bool {
        let Some(p) = &self.pointer else {
            return false;
        };
        if p.image.is_none() && !p.stale {
            // Off, with only what it covered owed.
            let owed = p.owed.is_some();
            if !owed {
                self.pointer = None;
            }
            return owed;
        }
        let frame = (self.source.x, self.source.y, self.width, self.height);
        let before = p.image.as_ref().and_then(|i| pointer_box(frame, i));
        let stale = p.stale;
        let mut image = None;
        let mut hot = p.hot;
        if stale {
            match self.conn.xfixes_get_cursor_image().map(|c| c.reply()) {
                Ok(Ok(c)) if c.width > 0 && c.height > 0 => {
                    let mut pixels = Vec::with_capacity(c.cursor_image.len() * 4);
                    for &px in &c.cursor_image {
                        pixels.extend_from_slice(&px.to_le_bytes());
                    }
                    hot = (c.xhot as i32, c.yhot as i32);
                    image = Some(composite::Pointer {
                        x: c.x as i32 - hot.0,
                        y: c.y as i32 - hot.1,
                        width: c.width as u32,
                        height: c.height as u32,
                        pixels,
                    });
                }
                _ => {}
            }
        } else {
            let Ok(Ok(at)) = self.conn.query_pointer(self.root).map(|c| c.reply()) else {
                return false;
            };
            let (x, y) = (at.root_x as i32 - hot.0, at.root_y as i32 - hot.1);
            let p = self.pointer.as_mut().expect("checked above");
            match &mut p.image {
                Some(i) if (i.x, i.y) == (x, y) => return false,
                Some(i) => (i.x, i.y) = (x, y),
                None => return false,
            }
        }
        let p = self.pointer.as_mut().expect("checked above");
        if stale {
            p.stale = false;
            p.hot = hot;
            p.image = image;
        }
        let after = p.image.as_ref().and_then(|i| pointer_box(frame, i));
        for r in [before, after].into_iter().flatten() {
            p.owed = Some(p.owed.map_or(r, |o| o.union(r)));
        }
        before.is_some() || after.is_some()
    }

    /// The shared memory grabs are written to, for an encoder that wants to
    /// page-lock it. Valid for as long as this capture lives.
    pub fn shared_memory(&self) -> (*mut u8, usize) {
        (self.addr, self.len)
    }

    /// The pixels of `rect`, as the last `fetch` left them.
    fn view(&self, rect: Rect) -> Grab<'_> {
        let stride = rect.width as usize * 4;
        // SAFETY: the mapping is `len` bytes, which holds the whole screen
        // and so any rectangle of it, and stays mapped until `self` is
        // dropped or resized, both of which need `&mut self`; the server
        // finished writing before it replied to the fetch.
        let pixels =
            unsafe { std::slice::from_raw_parts(self.addr, stride * rect.height as usize) };
        Grab {
            rect,
            pixels,
            stride,
        }
    }

    /// Lets go of the shared memory.
    fn unmap(&mut self) {
        if self.addr.is_null() {
            return;
        }
        let _ = self.conn.shm_detach(self.seg);
        let _ = self.conn.flush();
        // SAFETY: addr is the mapping made by `map_shared`; it is cleared
        // below, so it is unmapped once.
        unsafe { libc::shmdt(self.addr.cast()) };
        self.addr = std::ptr::null_mut();
    }
}

/// Makes a shared memory segment for a `width` by `height` screen and has
/// the X server attach it. Returns the server's name for it, its address
/// here and its length.
fn map_shared(
    conn: &RustConnection,
    width: u16,
    height: u16,
) -> anyhow::Result<(shm::Seg, *mut u8, usize)> {
    let len = width as usize * height as usize * 4;
    // SAFETY: plain SysV shared memory calls; results are checked.
    let (shmid, addr) = unsafe {
        let shmid = libc::shmget(libc::IPC_PRIVATE, len, libc::IPC_CREAT | 0o600);
        if shmid < 0 {
            bail!(
                "cannot create shared memory: {}",
                std::io::Error::last_os_error()
            );
        }
        let addr = libc::shmat(shmid, std::ptr::null(), 0);
        if addr as isize == -1 {
            let e = std::io::Error::last_os_error();
            libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut());
            bail!("cannot map shared memory: {e}");
        }
        (shmid, addr as *mut u8)
    };

    let seg = conn.generate_id()?;
    let attached = conn
        .shm_attach(seg, shmid as u32, false)
        .map_err(anyhow::Error::from)
        .and_then(|cookie| cookie.check().map_err(anyhow::Error::from));
    // Mark the segment for removal now that the server has it (or has
    // failed to take it): it then disappears when both sides detach, even
    // if this process is killed.
    // SAFETY: shmid is the segment created above.
    unsafe { libc::shmctl(shmid, libc::IPC_RMID, std::ptr::null_mut()) };
    if let Err(e) = attached {
        // SAFETY: addr is the mapping created above.
        unsafe { libc::shmdt(addr.cast()) };
        return Err(e.context("the X server could not attach the shared memory"));
    }
    Ok((seg, addr, len))
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        let _ = self.conn.xfixes_destroy_region(self.region);
        self.unmap();
    }
}

impl ScreenCapture for X11Capture {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        X11Capture::open(screen.display.as_deref())
    }

    fn describe(&self) -> String {
        "X11 MIT-SHM".to_owned()
    }

    fn width(&self) -> u32 {
        self.scaled
            .as_ref()
            .map_or(self.width as u32, Composite::width)
    }

    fn height(&self) -> u32 {
        self.scaled
            .as_ref()
            .map_or(self.height as u32, Composite::height)
    }

    fn area(&self) -> DesktopArea {
        DesktopArea {
            left: self.source.x as i32,
            top: self.source.y as i32,
            width: self.width as u32,
            height: self.height as u32,
        }
    }

    fn monitors(&self) -> Monitors {
        let mut list = self.listed();
        list.privacy = Some(self.privacy());
        list.one_screen = Some(self.one.state());
        list.only_screen = display::pretend_only();
        if self.can_fit.is_yes() {
            let (main, beside) = self.join_offers();
            list.join = Some(self.joins.listed(main, beside));
        }
        // The screen made for the viewer is not one of the computer's own,
        // unless it is the computer's one screen at another size.
        if let Some(made) = self.fitted.as_ref().filter(|f| f.extra) {
            list.added = list
                .monitors
                .iter()
                .find(|m| m.id == made.monitor)
                .map(Monitor::area);
            list.monitors.retain(|m| m.id != made.monitor);
        }
        if list.monitors.is_empty() {
            // No RandR 1.5: the root window is the one screen.
            let (width, height) = (self.root_size.0 as u32, self.root_size.1 as u32);
            list.monitors.push(Monitor {
                id: "screen".into(),
                name: "Screen".into(),
                x: 0,
                y: 0,
                width,
                height,
                primary: true,
                arranged: None,
            });
            if list.shown != Shown::Fitted {
                list.shown = Shown::Monitor("screen".into());
            }
            list.all = false;
        } else {
            let d = self.desktop();
            let sent = composite::all_size((d.width, d.height), self.limit);
            list.all_size = (sent != (d.width & !1, d.height & !1)).then_some([sent.0, sent.1]);
        }
        list
    }

    fn pieces(&self) -> Vec<Piece> {
        match self.shown {
            Shown::All if !self.monitors.is_empty() => self
                .monitors
                .iter()
                .map(|m| Piece::whole(DesktopArea::of(m.area())))
                .collect(),
            _ => vec![Piece::whole(self.area())],
        }
    }

    /// Fits every monitor as one picture within `limit`, from the next
    /// `resize` (which the session makes after this, with the encoder
    /// closed: the picture's memory changes). One monitor is sent as it is.
    /// Returns false: the size changes only at that resize.
    fn fit_within(&mut self, limit: (u32, u32)) -> anyhow::Result<bool> {
        if self.limit == Some(limit) {
            return Ok(false);
        }
        self.limit = Some(limit);
        // The size the menu says all monitors are sent at may change.
        self.epoch = self.epoch.wrapping_add(1);
        if self.shown == Shown::All && !self.monitors.is_empty() {
            let full = (self.width as u32, self.height as u32);
            if composite::all_size(full, self.limit) != (self.width(), self.height()) {
                self.resized = true;
            }
        }
        Ok(false)
    }

    fn monitors_epoch(&self) -> u32 {
        self.epoch
    }

    fn show(&mut self, wanted: &Shown) -> anyhow::Result<bool> {
        let mut wanted = wanted.clone();
        let mut screens_changed = false;
        if wanted == Shown::Fitted {
            // A made screen whose monitor went away (something else
            // changed the screens) is made anew, as a viewer's Try Again
            // asks.
            if self
                .fitted
                .as_ref()
                .is_some_and(|f| f.extra && !self.monitors.iter().any(|m| m.id == f.monitor))
            {
                self.fitted = None;
                self.joins.gone();
            }
            if self.fitted.is_none() {
                match self.make_fitted() {
                    Ok(()) => {
                        self.can_fit = Offer::Yes;
                        screens_changed = true;
                    }
                    Err(why) => {
                        tracing::warn!("no screen was made for the viewer: {why}");
                        // Its menu says why, and the picture stays one of
                        // the computer's own.
                        self.can_fit = Offer::No(why);
                        self.epoch = self.epoch.wrapping_add(1);
                        wanted = match self.shown {
                            Shown::Fitted => Shown::All,
                            _ => self.shown.clone(),
                        };
                    }
                }
            }
        } else if (wanted != Shown::All || !self.fitted.as_ref().is_some_and(|f| f.extra))
            && self.fitted.take().is_some()
        {
            // One of the computer's own again: the made screen goes. All
            // Monitors holds it, so it stays for that.
            self.joins.gone();
            screens_changed = true;
        }
        if screens_changed {
            // The made screen is never blanked, and the monitors are read
            // again at the resize that follows. Monitors already blank stay
            // so: what they were blanked from leaves out a screen made
            // since, which lights an output that was off.
            if self.private && self.blanked.is_none() {
                self.apply_privacy();
            }
            self.wanted = wanted;
            self.resized = true;
            return Ok(true);
        }
        self.wanted = wanted.clone();
        let shown = self.listed().resolve(&wanted);
        let changes = shown != self.shown || self.source_for(&shown) != Some(self.source);
        if changes {
            self.resized = true;
        }
        Ok(changes)
    }

    fn set_viewer(&mut self, viewer: ViewerScreen) -> anyhow::Result<bool> {
        if self.viewer == Some(viewer) {
            return Ok(false);
        }
        self.viewer = Some(viewer);
        let Some(made) = &mut self.fitted else {
            return Ok(false);
        };
        let resized =
            display::forced_failure(true).and_then(|()| made.resize(display::plan(viewer, false)));
        match resized {
            Ok(()) => {
                self.resized = true;
                Ok(true)
            }
            Err(e) => {
                tracing::warn!("the viewer's screen keeps its size: {e:#}");
                Ok(false)
            }
        }
    }

    fn draw_pointer(&mut self, on: bool) -> bool {
        if !on {
            // What it covered is drawn again without it.
            let owed = self
                .pointer
                .take()
                .and_then(|p| p.image)
                .and_then(|i| self.pointer_box(&i));
            if let Some(r) = owed {
                self.pointer = Some(InPicture {
                    image: None,
                    hot: (0, 0),
                    stale: false,
                    owed: Some(r),
                });
            }
            return false;
        }
        let watched = self
            .conn
            .xfixes_select_cursor_input(self.root, xfixes::CursorNotifyMask::DISPLAY_CURSOR)
            .map_err(anyhow::Error::from)
            .and_then(|c| c.check().map_err(anyhow::Error::from));
        if let Err(e) = watched {
            tracing::info!("the pointer stays out of the picture: {e:#}");
            return false;
        }
        self.pointer = Some(InPicture {
            image: None,
            hot: (0, 0),
            stale: true,
            owed: None,
        });
        true
    }

    fn set_privacy(&mut self, on: bool) {
        self.private = on;
        self.apply_privacy();
        if let (Some(how), Some(made)) = (self.joins.privacy_changed(on), &mut self.fitted) {
            let joined = made.join(how);
            self.joins.did(how, joined);
        }
    }

    fn set_one_screen(&mut self, want: Option<display::one::Want>) {
        let made = self.fitted.as_ref().map(|f| f.monitor.clone());
        let keep = display::one::kept(&self.monitors(), made.as_deref(), want.as_ref());
        let x = self.display.clone();
        self.one.set(want, keep, |keep, sized| {
            screens::one_screen(x.as_deref(), keep, sized)
        });
        // The server says what changed; the monitors are read again.
        self.recheck = true;
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn someone_here(&mut self) -> bool {
        display::join::someone_here(display::join::read_x11(self.display.as_deref()))
    }

    fn made_id(&self) -> Option<String> {
        self.fitted
            .as_ref()
            .filter(|f| f.extra)
            .map(|f| f.monitor.clone())
    }

    fn set_join(&mut self, how: Option<Join>, soft: bool, private: bool) {
        let display = self.display.clone();
        self.joins.told(how, soft, private, || {
            display::join::read_x11(display.as_deref())
        });
        if let (Some(how), Some(made)) = (self.joins.change(), &mut self.fitted) {
            let joined = made.join(how);
            self.joins.did(how, joined);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// Waits until the screen changes or `deadline` passes. Returns whether
    /// it changed.
    fn wait_for_change(&mut self, deadline: Instant) -> anyhow::Result<bool> {
        loop {
            // Events may already sit in the connection's buffer, read while
            // an earlier request waited for its reply.
            let mut changed = false;
            while let Some(event) = self.conn.poll_for_event()? {
                match event {
                    Event::DamageNotify(_) => changed = true,
                    Event::XfixesCursorNotify(_) => {
                        if let Some(p) = &mut self.pointer {
                            p.stale = true;
                        }
                    }
                    Event::ConfigureNotify(e) if e.window == self.root => {
                        // The event may be an old one (a mode change sends
                        // a few, some of sizes on the way): the size now
                        // is what counts.
                        if (e.width & !1, e.height & !1) != self.root_size {
                            self.read_root_size()?;
                            changed |= self.resized;
                        }
                        // Also sent when a monitor is defined or deleted.
                        self.recheck = true;
                    }
                    Event::RandrScreenChangeNotify(_) | Event::RandrNotify(_) => {
                        self.recheck = true;
                    }
                    Event::PropertyNotify(e)
                        if e.window == self.root && self.marks.is_list(e.atom) =>
                    {
                        self.marks.read(&self.conn, self.root);
                    }
                    Event::DestroyNotify(e) => self.marks.destroyed(e.window),
                    _ => {}
                }
            }
            if self.recheck {
                self.recheck_monitors()?;
                changed |= self.resized;
            }
            // Something else may have lit a blanked monitor again.
            if let Some(blanked) = &mut self.blanked {
                blanked.keep();
            }
            changed |= self.note_pointer();
            if changed {
                return Ok(true);
            }
            let mut left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            if self.pointer.is_some() {
                left = left.min(POINTER_EVERY);
            }
            let mut fd = libc::pollfd {
                fd: self.conn.stream().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let ms = left.as_millis().clamp(1, 1000) as i32;
            // SAFETY: one valid pollfd; the fd belongs to the live connection.
            unsafe { libc::poll(&mut fd, 1, ms) };
        }
    }

    /// Grabs the whole screen.
    fn grab_all(&mut self) -> anyhow::Result<Grab<'_>> {
        // Clear the damage first: anything that changes from here on is
        // reported again, even if it also made it into this grab.
        self.conn
            .damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
        let all = Rect {
            x: 0,
            y: 0,
            width: self.width as u32,
            height: self.height as u32,
        };
        self.fetch(all)?;
        // Not `if let`: the borrow it returns would outlive the branch
        // (a borrow checker limit), so the check and the borrow are apart.
        #[allow(clippy::unnecessary_unwrap)]
        if self.scaled.is_some() {
            let c = self.scaled.as_mut().expect("checked just above");
            // SAFETY: as in `view`: the mapping holds the whole source,
            // written before the fetch returned, and is not touched while
            // this borrow lives (`&mut self` is held).
            let data = unsafe { std::slice::from_raw_parts(self.addr, self.len) };
            let px = Pixels {
                data,
                stride: all.width as usize * 4,
                origin: (0, 0),
                swap: false,
            };
            c.put(0, &px, all);
            return Ok(c.grab_all());
        }
        Ok(self.view(all))
    }

    /// Grabs the smallest rectangle holding everything that changed since
    /// the last grab. `None` when nothing did.
    ///
    /// Changes that land after this call raise a new damage event, so none
    /// are missed between grabs.
    /// What changed is read off the X server at the grab.
    fn grabs_now(&self) -> bool {
        true
    }

    fn grab_changed(&mut self) -> anyhow::Result<Option<Grab<'_>>> {
        // Move the accumulated damage into our region, clearing it on the
        // server, then ask where it was.
        self.conn
            .damage_subtract(self.damage, x11rb::NONE, self.region)?;
        let extents = self
            .conn
            .xfixes_fetch_region(self.region)?
            .reply()
            .context("the X server would not say what changed")?
            .extents;
        // Clip to the part of the screen being shared, in its own
        // coordinates.
        let (sx, sy) = (self.source.x as i32, self.source.y as i32);
        let (w, h) = (self.width as i32, self.height as i32);
        let left = (extents.x as i32 - sx).clamp(0, w) as u32;
        let top = (extents.y as i32 - sy).clamp(0, h) as u32;
        let right = (extents.x as i32 + extents.width as i32 - sx).clamp(0, w) as u32;
        let bottom = (extents.y as i32 + extents.height as i32 - sy).clamp(0, h) as u32;
        let damaged = (right > left && bottom > top).then_some(Rect {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        });
        // Where the pointer was and is, when it moved.
        let owed = self.pointer.as_mut().and_then(|p| p.owed.take());
        let rect = match (damaged, owed) {
            (Some(d), Some(o)) => d.union(o),
            (Some(r), None) | (None, Some(r)) => r,
            (None, None) => return Ok(None),
        };
        self.fetch(rect)?;
        if self.resized {
            return Ok(None);
        }
        // Not `if let`: the borrow it returns would outlive the branch
        // (a borrow checker limit), so the check and the borrow are apart.
        #[allow(clippy::unnecessary_unwrap)]
        if self.scaled.is_some() {
            let c = self.scaled.as_mut().expect("checked just above");
            let stride = rect.width as usize * 4;
            // SAFETY: as in `grab_all`; the fetch packed `rect` at the
            // start of the mapping.
            let data =
                unsafe { std::slice::from_raw_parts(self.addr, stride * rect.height as usize) };
            let px = Pixels {
                data,
                stride,
                origin: (rect.x, rect.y),
                swap: false,
            };
            c.put(0, &px, rect);
            return Ok(c.grab_changed());
        }
        Ok(Some(self.view(rect)))
    }

    fn pinnable_memory(&self) -> Option<(*mut u8, usize)> {
        match &self.scaled {
            Some(c) => Some(c.memory()),
            None => Some(self.shared_memory()),
        }
    }

    fn resized(&self) -> bool {
        self.resized
    }

    fn retarget(&mut self) -> anyhow::Result<bool> {
        // Every monitor as one picture is put together, and a made screen
        // changes the monitors: those take `resize`.
        if self.addr.is_null()
            || self.scaled.is_some()
            || !self.gaps.is_empty()
            || matches!(self.shown, Shown::All | Shown::Fitted)
        {
            return Ok(false);
        }
        let root = self.read_root_size()?;
        if root != self.root_size || self.read_monitors()? != self.monitors {
            return Ok(false);
        }
        let shown = self.listed().resolve(&self.wanted);
        if !matches!(shown, Shown::Monitor(_)) {
            return Ok(false);
        }
        let Some(source) = self.source_for(&shown) else {
            return Ok(false);
        };
        if (source.width, source.height) != (self.width as u32, self.height as u32) {
            return Ok(false);
        }
        // The same memory, read from another part of the root window.
        if shown != self.shown {
            self.shown = shown;
            self.epoch = self.epoch.wrapping_add(1);
        }
        self.wanted = self.shown.clone();
        self.source = source;
        self.resized = false;
        self.conn
            .damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
        Ok(true)
    }

    fn resize(&mut self) -> anyhow::Result<()> {
        let (rw, rh) = self.read_root_size()?;
        if rw < 2 || rh < 2 {
            bail!("the X screen reports an unusable size of {rw}x{rh}");
        }
        self.root_size = (rw, rh);
        let monitors = self.read_monitors()?;
        if monitors != self.monitors {
            self.monitors = monitors;
            self.offer_one();
            self.epoch = self.epoch.wrapping_add(1);
        }
        let shown = self.listed().resolve(&self.wanted);
        // A monitor off the screen falls back to the whole root window.
        let (shown, source) = match self.source_for(&shown) {
            Some(source) => (shown, source),
            None => (
                Shown::All,
                self.source_for(&Shown::All).expect("the root is usable"),
            ),
        };
        if shown != self.shown {
            self.shown = shown;
            self.epoch = self.epoch.wrapping_add(1);
        }
        // What stands in for a monitor that went away stays, even when it
        // comes back: the picture changes only when the viewer asks.
        self.wanted = self.shown.clone();
        self.source = source;
        let (width, height) = (source.width as u16, source.height as u16);
        if (width, height) != (self.width, self.height) || self.addr.is_null() {
            self.unmap();
            // On failure nothing is mapped, and the session ends.
            let (seg, addr, len) = map_shared(&self.conn, width, height)?;
            (self.seg, self.addr, self.len) = (seg, addr, len);
        }
        (self.width, self.height) = (width, height);
        // Every monitor: blacken what lies between them, and scale down
        // what is too large.
        let all = self.shown == Shown::All && !self.monitors.is_empty();
        self.gaps = if all {
            let source = Area {
                x: source.x as i32,
                y: source.y as i32,
                width: source.width,
                height: source.height,
            };
            let monitors: Vec<Area> = self.monitors.iter().map(Monitor::area).collect();
            composite::gaps(source, &monitors)
        } else {
            Vec::new()
        };
        let full = (width as u32, height as u32);
        self.scaled = (all && composite::all_size(full, self.limit) != full).then(|| {
            let mut c = Composite::new(
                &[Area {
                    x: 0,
                    y: 0,
                    width: full.0,
                    height: full.1,
                }],
                true,
            );
            c.layout(None, self.limit);
            tracing::info!(
                "every monitor, {}x{}, is sent scaled down to {}x{}",
                full.0,
                full.1,
                c.width(),
                c.height()
            );
            c
        });
        self.resized = false;
        // Everything is new; the next grab is the whole screen anyway.
        self.conn
            .damage_subtract(self.damage, x11rb::NONE, x11rb::NONE)?;
        Ok(())
    }
}

/// The monitors the X server on `conn` lists now, in its order.
fn monitors_of(conn: &RustConnection, root: u32) -> anyhow::Result<Vec<Monitor>> {
    let reply = conn
        .randr_get_monitors(root, true)?
        .reply()
        .context("the X server would not list its monitors")?;
    let mut out = Vec::with_capacity(reply.monitors.len());
    for m in reply.monitors {
        if m.width < 2 || m.height < 2 {
            continue;
        }
        let name = conn
            .get_atom_name(m.name)?
            .reply()
            .map(|r| String::from_utf8_lossy(&r.name).into_owned())
            .unwrap_or_else(|_| format!("Monitor {}", out.len() + 1));
        out.push(Monitor {
            id: name.clone(),
            name,
            x: m.x as i32,
            y: m.y as i32,
            width: m.width as u32,
            height: m.height as u32,
            primary: m.primary,
            arranged: None,
        });
    }
    Ok(out)
}

/// The monitors of `display` (or `$DISPLAY`) as its X server lists them
/// now, on a connection of their own that captures nothing: for choosing
/// a guest's screen while no picture is open
/// (`crate::display::list_monitors`).
pub fn list_monitors(display: Option<&str>) -> anyhow::Result<Vec<Monitor>> {
    let (conn, screen) = RustConnection::connect(display).context("cannot open the X display")?;
    let root = conn.setup().roots[screen].root;
    let version = conn.randr_query_version(1, 5)?.reply()?;
    if (version.major_version, version.minor_version) < (1, 5) {
        bail!("the X server lists no monitors (it has no RandR 1.5)");
    }
    monitors_of(&conn, root)
}
