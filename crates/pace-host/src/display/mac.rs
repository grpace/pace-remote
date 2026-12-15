//! Screens on macOS.
//!
//! **A screen the viewer's size** is a `CGVirtualDisplay`: a display that
//! exists only in software, which the window server lays the desktop out
//! on like any monitor and ScreenCaptureKit reads. It needs no driver and
//! no administrator. macOS has two scales, so a viewer at 150% or more
//! gets a Retina display (the desktop at half the pixels, in points) and
//! one below gets a display at one pixel a point.
//!
//! **The privacy screen** sets the brightness table of every display but
//! the made one to black. ScreenCaptureKit reads the picture before that
//! table, so the viewer sees the screen and the Mac's own displays show
//! black. macOS puts the tables back by itself when the process that set
//! them ends, however it ends, so a host that crashes leaves no display
//! dark.

use super::Fit;
use pace_protocol::monitor::Join;
use std::{
    ffi::{CString, c_char, c_int, c_void},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn pace_vd_available() -> c_int;
    fn pace_vd_create(
        width: u32,
        height: u32,
        hidpi: c_int,
        serial: u32,
        name: *const c_char,
        display_id: *mut u32,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut c_void;
    fn pace_vd_destroy(handle: *mut c_void);
    fn pace_vd_resize(
        handle: *mut c_void,
        width: u32,
        height: u32,
        hidpi: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn pace_vd_make_main(made: u32) -> c_int;
    fn pace_vd_restore_main();
    fn pace_vd_place_beside(made: u32) -> c_int;
    fn pace_vd_is_beside(made: u32) -> c_int;
    fn pace_gamma_blank(except: u32) -> c_int;
    fn pace_gamma_is_black(id: u32) -> c_int;
    fn pace_gamma_restore();
    fn pace_one_modes(id: u32, widths: *mut u32, heights: *mut u32, most: c_int) -> c_int;
    fn pace_one_screen(keep: u32, others: *const u32, count: c_int, mode: c_int) -> c_int;
    fn pace_one_state(
        id: u32,
        builtin: *mut c_int,
        active: *mut c_int,
        mirrors: *mut u32,
        x: *mut f64,
        y: *mut f64,
        width: *mut u32,
        height: *mut u32,
    ) -> c_int;
    fn pace_one_online(ids: *mut u32, most: c_int) -> c_int;
}

/// One Screen (`super::one`) on a Mac, until dropped: every other display
/// mirrors the one kept, since macOS turns no display off for a program,
/// and the kept one in the mode nearest the viewer's shape when asked. Made
/// for this process alone: macOS puts it all back when the process ends,
/// however it ends, so nothing else need hold the way back.
pub struct One;

impl Drop for One {
    fn drop(&mut self) {
        // SAFETY: no arguments.
        unsafe { pace_vd_restore_main() };
    }
}

/// Keeps the display `keep` (its ID) alone, sized to `sized` when asked:
/// every other active display mirrors it.
pub fn one_screen(
    keep: u32,
    sized: Option<(u32, u32)>,
) -> anyhow::Result<(One, Option<super::one::Sized>)> {
    // A display made for another device (its second screen) stays as it is.
    let made = super::made::ids();
    let others: Vec<u32> = crate::macos::displays()
        .iter()
        .filter(|m| !made.contains(&m.id))
        .filter_map(|m| m.id.parse().ok())
        .filter(|&id| id != keep)
        .collect();
    one_screen_among(keep, &others, sized)
}

/// One Screen with only the displays `others` mirroring `keep`: what
/// `one_screen` does, and what its check (`one-screen-test`) runs on
/// displays it made, so that no real display is touched.
pub fn one_screen_among(
    keep: u32,
    others: &[u32],
    sized: Option<(u32, u32)>,
) -> anyhow::Result<(One, Option<super::one::Sized>)> {
    use super::one::{Mode, nearest_mode};
    const MOST: usize = 256;
    let (mut widths, mut heights) = ([0u32; MOST], [0u32; MOST]);
    let mut index = -1;
    let sized = sized.map(|viewer| {
        // SAFETY: both arrays hold MOST entries, as said.
        let n = unsafe {
            pace_one_modes(
                keep,
                widths.as_mut_ptr(),
                heights.as_mut_ptr(),
                MOST as c_int,
            )
        }
        .clamp(0, MOST as c_int) as usize;
        let modes: Vec<Mode<usize>> = (0..n)
            .map(|i| Mode {
                id: i,
                width: widths[i],
                height: heights[i],
            })
            .collect();
        let now = crate::macos::displays()
            .into_iter()
            .find(|m| m.id == keep.to_string())
            .map_or((0, 0), |m| (m.width, m.height));
        match nearest_mode(&modes, now, viewer) {
            Ok(mode) => {
                index = mode.id as c_int;
                Ok((mode.width, mode.height))
            }
            Err(why) => Err(why.to_owned()),
        }
    });
    // SAFETY: `others` is read for its length only.
    let refused = unsafe { pace_one_screen(keep, others.as_ptr(), others.len() as c_int, index) };
    if refused != 0 {
        return Err(anyhow::anyhow!(
            "macOS would not mirror its other displays onto this one (CGError {refused})"
        )
        .context(super::one::Why(
            "macOS would not mirror its other displays onto this one, which it refuses while \
             they sleep"
                .to_owned(),
        )));
    }
    Ok((One, sized))
}

/// What macOS says of each display online, mirrored ones included, one
/// line each: for One Screen's check, before, during and after.
pub fn display_states() -> Vec<String> {
    let mut ids = [0u32; 16];
    // SAFETY: the buffer holds 16 IDs and that is the limit passed.
    let n = unsafe { pace_one_online(ids.as_mut_ptr(), 16) }.clamp(0, 16) as usize;
    ids[..n]
        .iter()
        .map(|&id| {
            let (mut builtin, mut active, mut mirrors) = (0, 0, 0u32);
            let (mut x, mut y, mut width, mut height) = (0.0, 0.0, 0u32, 0u32);
            // SAFETY: every out-pointer is a local.
            unsafe {
                pace_one_state(
                    id,
                    &mut builtin,
                    &mut active,
                    &mut mirrors,
                    &mut x,
                    &mut y,
                    &mut width,
                    &mut height,
                )
            };
            format!(
                "display {id}{}: {width}x{height} at {x},{y}{}{}",
                if builtin != 0 { " (built in)" } else { "" },
                if active != 0 { "" } else { ", not active" },
                if mirrors != 0 {
                    format!(", mirrors {mirrors}")
                } else {
                    String::new()
                }
            )
        })
        .collect()
}

/// `pace-host one-screen-test`: One Screen on displays made for the check
/// alone, so the Mac's own displays are never mirrored or resized.
pub struct OneScreenTest {
    pub made: Vec<(u32, u32)>,
    pub sized: Option<(u32, u32)>,
    pub seconds: u64,
    pub die: bool,
    pub dry_run: bool,
    /// Displays a viewer was made, by another process, to use instead.
    pub take: Vec<u32>,
    pub list: bool,
}

impl OneScreenTest {
    pub fn run(self) -> anyhow::Result<()> {
        let say = |when: &str| {
            println!("{when}:");
            for line in display_states() {
                println!("  {line}");
            }
        };
        say("now");
        if self.list {
            for m in crate::macos::displays() {
                println!("  display {} is named {:?}", m.id, m.name);
            }
            return Ok(());
        }
        let mut displays = Vec::new();
        let ids: Vec<u32> = if self.take.is_empty() {
            for &(width, height) in &self.made {
                let display = Virtual::make(Fit {
                    width,
                    height,
                    scale: 100,
                })?;
                println!("made display {} at {width}x{height}", display.id);
                displays.push(display);
            }
            std::thread::sleep(Duration::from_secs(1));
            say("with the displays made");
            displays.iter().map(|d| d.id).collect()
        } else {
            let listed = crate::macos::displays();
            for id in &self.take {
                let made_for_a_viewer = listed
                    .iter()
                    .any(|m| m.id == id.to_string() && m.name.contains("(Viewer)"));
                anyhow::ensure!(
                    made_for_a_viewer,
                    "display {id} is not one Pace Remote made for a viewer; this check takes no other"
                );
            }
            self.take.clone()
        };
        anyhow::ensure!(
            ids.len() >= 2,
            "give at least two displays: one kept, one mirrored"
        );
        let keep = ids[0];
        let others = &ids[1..];
        let (mut widths, mut heights) = ([0u32; 64], [0u32; 64]);
        // SAFETY: both arrays hold 64 entries, as said.
        let n = unsafe { pace_one_modes(keep, widths.as_mut_ptr(), heights.as_mut_ptr(), 64) }
            .clamp(0, 64) as usize;
        let modes: Vec<_> = widths[..n].iter().zip(&heights[..n]).collect();
        println!("display {keep}'s modes: {modes:?}");
        if self.dry_run {
            println!("would keep {keep} and mirror {others:?} onto it, and nothing else");
            println!("holding the displays for {} s", self.seconds);
            std::thread::sleep(Duration::from_secs(self.seconds));
            drop(displays);
            std::thread::sleep(Duration::from_secs(3));
            say("after");
            return Ok(());
        }
        let (one, note) = one_screen_among(keep, others, self.sized)?;
        println!("kept {keep}, mirrored {others:?}; sized: {note:?}");
        std::thread::sleep(Duration::from_secs(1));
        say("during");
        std::thread::sleep(Duration::from_secs(self.seconds));
        if self.die {
            println!("ending without putting anything back");
            std::process::abort();
        }
        drop(one);
        std::thread::sleep(Duration::from_secs(1));
        say("after One Screen");
        drop(displays);
        std::thread::sleep(Duration::from_secs(3));
        say("after");
        Ok(())
    }
}

/// Whether this macOS makes displays, or why not.
pub fn offer() -> Result<(), String> {
    // SAFETY: no arguments.
    if unsafe { pace_vd_available() } != 0 {
        Ok(())
    } else {
        Err("this version of macOS has no virtual displays".to_owned())
    }
}

/// Whether a display made now would be the Mac's only one
/// (`crate::macos::no_own_display`), or the host was told to behave as
/// if (`super::pretend_only`).
pub fn only_screen(made: Option<u32>) -> bool {
    crate::macos::no_own_display(made) || super::pretend_only()
}

/// The scale macOS gives a display asked for at `scale` percent.
pub fn retina(scale: u32) -> bool {
    scale >= 150
}

/// A display made for a viewer, until dropped.
pub struct Virtual {
    raw: *mut c_void,
    /// Its display ID, which the capture shows.
    pub id: u32,
    pub fit: Fit,
    /// Its longer side when made: as large as it can be made, either way
    /// up, in place.
    most: u32,
    /// Whether it is the main display now.
    main: AtomicBool,
}

// SAFETY: the display is one retained object, made and released by the
// shim; nothing here reads it from two threads.
unsafe impl Send for Virtual {}

impl Virtual {
    /// Makes a display of `fit`'s size and waits until the window server
    /// lists it at that size.
    ///
    /// macOS remembers the mode each display was last in, by its vendor,
    /// product and serial numbers, and puts one it knows back in that
    /// mode. So each size has a serial of its own, and a display that
    /// still comes up at another size (someone changed its resolution in
    /// System Settings while it was there) is made once more under a
    /// second serial. The mode cannot be set from here instead: a process
    /// that runs no main run loop is told nothing of a display that
    /// appeared after it started, and CoreGraphics lists no modes for it.
    pub fn make(fit: Fit) -> anyhow::Result<Self> {
        let serial = (fit.width << 16) ^ (fit.height << 2) ^ (retina(fit.scale) as u32);
        let mut last = None;
        for again in [0u32, 2] {
            match Self::make_as(fit, serial ^ again) {
                Ok(made) => return Ok(made),
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("two tries were made"))
    }

    fn make_as(fit: Fit, serial: u32) -> anyhow::Result<Self> {
        let name =
            CString::new(format!("{} (Viewer)", crate::platform::hostname())).unwrap_or_default();
        let mut err = [0 as c_char; 256];
        let mut id = 0u32;
        // SAFETY: the out-pointers are locals; `err` is writable for its
        // length and `name` is NUL-terminated.
        let raw = unsafe {
            pace_vd_create(
                fit.width,
                fit.height,
                retina(fit.scale) as c_int,
                serial,
                name.as_ptr(),
                &mut id,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if raw.is_null() {
            // SAFETY: the shim NUL-terminates within the buffer.
            let why = unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
            anyhow::bail!("{why}");
        }
        let made = Self {
            raw,
            id,
            fit,
            most: fit.width.max(fit.height),
            main: AtomicBool::new(false),
        };
        crate::macos::set_made_display(id, if retina(fit.scale) { 2.0 } else { 1.0 });
        let size = listed_at(id, fit)?;
        tracing::info!(
            "made a {}x{} display for the viewer{}",
            size.0,
            size.1,
            if retina(fit.scale) { ", Retina" } else { "" }
        );
        Ok(made)
    }

    /// Gives the display `fit`'s size in place, as when the viewer's device
    /// turned on its side: the display, its ID and the windows on it stay.
    /// Fails for a size larger than it was made for, or one macOS does not
    /// list in time; the caller then makes another display.
    pub fn resize(&mut self, fit: Fit) -> anyhow::Result<()> {
        anyhow::ensure!(
            fit.width.max(fit.height) <= self.most,
            "the display was made for at most {0}x{0}",
            self.most
        );
        let mut err = [0 as c_char; 256];
        // SAFETY: `raw` came from pace_vd_create and is live until drop;
        // `err` is writable for its length.
        let done = unsafe {
            pace_vd_resize(
                self.raw,
                fit.width,
                fit.height,
                retina(fit.scale) as c_int,
                err.as_mut_ptr(),
                err.len(),
            )
        };
        if done != 0 {
            // SAFETY: the shim NUL-terminates within the buffer.
            let why = unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }.to_string_lossy();
            anyhow::bail!("{why}");
        }
        crate::macos::set_made_display(self.id, if retina(fit.scale) { 2.0 } else { 1.0 });
        listed_at(self.id, fit)?;
        self.fit = fit;
        tracing::info!(
            "the display made for the viewer is now {}x{}",
            fit.width,
            fit.height
        );
        Ok(())
    }

    /// Joins the desktop as the main display, where the menu bar, the Dock
    /// and every open window go, or beside the others, right of them,
    /// where nothing moves. For this process only: macOS undoes it when
    /// the process ends.
    pub fn join(&self, how: Join) -> anyhow::Result<()> {
        match how {
            Join::Main => {
                // SAFETY: plain call with a display ID macOS listed.
                if unsafe { pace_vd_make_main(self.id) } == 0 {
                    anyhow::bail!("macOS would not make it the main display");
                }
                self.main.store(true, Ordering::Relaxed);
            }
            Join::Beside => {
                if self.main.swap(false, Ordering::Relaxed) {
                    // SAFETY: plain call.
                    unsafe { pace_vd_restore_main() };
                }
                // macOS finishes arranging a new display on its own time
                // and can then undo a place given too soon, so the place
                // is checked and given again until it holds.
                for _ in 0..12 {
                    // SAFETY: plain call with a display ID macOS listed.
                    if unsafe { pace_vd_place_beside(self.id) } == 0 {
                        anyhow::bail!("macOS would not put it beside the other displays");
                    }
                    std::thread::sleep(Duration::from_millis(80));
                    // SAFETY: as above.
                    if unsafe { pace_vd_is_beside(self.id) } != 0 {
                        return Ok(());
                    }
                }
                anyhow::bail!("macOS would not keep it beside the other displays");
            }
        }
        Ok(())
    }
}

/// Waits until macOS lists display `id` at `fit`'s size, and says the size.
fn listed_at(id: u32, fit: Fit) -> anyhow::Result<(u32, u32)> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let listed = crate::macos::displays()
            .into_iter()
            .find(|m| m.id == id.to_string())
            .map(|m| (m.width, m.height));
        match listed {
            Some(size) if size == (fit.width, fit.height) => return Ok(size),
            other if Instant::now() > deadline => match other {
                Some((w, h)) => anyhow::bail!(
                    "macOS made the display at {w}x{h}, not the {}x{} asked for",
                    fit.width,
                    fit.height
                ),
                // A process that runs no system events is told nothing of
                // a display that appears after its first
                // (`crate::macos::with_display_events`).
                None => anyhow::bail!("macOS made the display but never listed it"),
            },
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

impl Drop for Virtual {
    fn drop(&mut self) {
        // Back where the person arranged them, before the main display
        // goes. (If the host dies first, macOS does this itself.)
        // SAFETY: plain call.
        unsafe { pace_vd_restore_main() };
        crate::macos::set_made_display(0, 1.0);
        // SAFETY: `raw` came from pace_vd_create and is released once.
        unsafe { pace_vd_destroy(self.raw) };
        tracing::info!("the display made for the viewer is gone");
    }
}

/// The Mac's own displays blanked, until dropped.
pub struct Blanked {
    except: u32,
    checked: Instant,
}

/// Whether the Mac has a display of its own to blank beside `except`.
pub fn can_blank(except: Option<u32>) -> Result<(), String> {
    let own = crate::macos::displays()
        .iter()
        .filter(|m| Some(m.id.as_str()) != except.map(|e| e.to_string()).as_deref())
        .count();
    if own == 0 {
        return Err("it has no display of its own to blank".to_owned());
    }
    Ok(())
}

/// Blanks every display but `except` (the one made for the viewer).
pub fn blank(except: Option<u32>) -> anyhow::Result<Blanked> {
    can_blank(except).map_err(|why| anyhow::anyhow!(why))?;
    let except = except.unwrap_or(0);
    // SAFETY: plain call.
    let blanked = unsafe { pace_gamma_blank(except) };
    if blanked <= 0 {
        anyhow::bail!("macOS would not set its displays' brightness");
    }
    tracing::info!(
        "the privacy screen is on: {} blanked",
        pace_protocol::text::count(blanked as usize, "display")
    );
    Ok(Blanked {
        except,
        checked: Instant::now(),
    })
}

impl Blanked {
    /// Blanks every display but `except` from now on, when a display made
    /// for the viewer came or went. Nothing is lit in between: what was
    /// blank stays blank, and a display made since was never blanked.
    pub fn retarget(&mut self, except: Option<u32>) {
        self.except = except.unwrap_or(0);
        // SAFETY: plain call.
        unsafe { pace_gamma_blank(self.except) };
        self.checked = Instant::now();
    }

    /// Blanks again what macOS lit meanwhile: Night Shift, True Tone and a
    /// change of displays each write the tables anew. Looks once a second
    /// at most.
    pub fn keep(&mut self) {
        if self.checked.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.checked = Instant::now();
        let lit = crate::macos::displays().iter().any(|m| {
            let id: u32 = m.id.parse().unwrap_or(0);
            // SAFETY: plain query.
            id != self.except && unsafe { pace_gamma_is_black(id) } == 0
        });
        if lit {
            // SAFETY: plain call.
            unsafe { pace_gamma_blank(self.except) };
        }
    }
}

impl Drop for Blanked {
    fn drop(&mut self) {
        // SAFETY: plain call.
        unsafe { pace_gamma_restore() };
        tracing::info!("the privacy screen is off: the displays show again");
    }
}
