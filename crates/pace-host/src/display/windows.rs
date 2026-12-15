//! Screens on Windows.
//!
//! **A screen the viewer's size.** Windows makes a display only through a
//! display driver (an indirect display driver, IddCx). Pace Remote has its
//! own, installed only when a person turns it on (`pace share screens
//! --install`, `crate::windows::display_driver`). With it, a monitor of
//! the viewer's size is added for the session and goes when its handle
//! closes, also if the host crashes.
//!
//! Without it, this module works with what a computer already has: where
//! a monitor of another virtual display driver is attached to the desktop
//! (a computer with no monitor usually runs one), that monitor is put in
//! a mode of the viewer's size for as long as the session lasts, when the
//! driver lists such a mode. The change is the kind Windows undoes by
//! itself when the program that made it ends (`CDS_FULLSCREEN`). With
//! neither, the viewer is told why, and sees the computer's own screen.
//!
//! **The privacy screen** covers each of the computer's own monitors with
//! a black window that is left out of every capture
//! (`WDA_EXCLUDEFROMCAPTURE`, Windows 10 version 2004 and later) and lets
//! the pointer through. The viewer sees the desktop; the monitor shows
//! black. The windows belong to this process and go with it, however it
//! ends. They do not cover the desktops Windows keeps apart (the sign-in
//! screen, a permission prompt), which show on the monitor as always.

use super::{
    Fit,
    guard::{Guard, Undo},
    windows_driver,
};
use anyhow::{Context, bail};
use pace_protocol::monitor::Join;
use std::sync::atomic::{AtomicU32, Ordering};
use windows::{
    Win32::{
        Devices::Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_MODE_INFO,
            DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DisplayConfigGetDeviceInfo,
            GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
            SDC_ALLOW_CHANGES, SDC_APPLY, SDC_USE_DATABASE_CURRENT,
            SDC_USE_SUPPLIED_DISPLAY_CONFIG, SetDisplayConfig,
        },
        Foundation::{COLORREF, ERROR_SUCCESS, HWND, LPARAM, WPARAM},
        Graphics::Gdi::{
            CDS_FULLSCREEN, CDS_TYPE, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
            DISPLAY_DEVICE_ATTACHED_TO_DESKTOP, DISPLAY_DEVICEW, DM_PELSHEIGHT, DM_PELSWIDTH,
            ENUM_DISPLAY_SETTINGS_FLAGS, ENUM_DISPLAY_SETTINGS_MODE, EnumDisplayDevicesW,
            EnumDisplaySettingsExW,
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_TOPMOST, LWA_ALPHA,
            MSG, PostThreadMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowPos, TranslateMessage,
            WDA_EXCLUDEFROMCAPTURE, WINDOW_STYLE, WM_QUIT, WS_EX_LAYERED, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_VISIBLE,
        },
    },
    core::{PCWSTR, w},
};

/// Why this computer has no screen to give a viewer, when it has none.
pub const NO_DRIVER: &str = "Windows makes a screen only through a display driver, and this computer \
                             has none. To add Pace Remote's, open Pace Remote on it and choose \
                             Add Screens on This Computer under This Computer, or run `pace \
                             share screens --install` as administrator";

/// The refresh rate a monitor is asked for: the host's `fps` setting.
static REFRESH_HZ: AtomicU32 = AtomicU32::new(60);

/// Sets the refresh rate of monitors made from now on.
pub fn set_refresh(hz: u32) {
    REFRESH_HZ.store(hz.clamp(30, 240), Ordering::Relaxed);
}

fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// A monitor of a virtual display driver that is part of the desktop: its
/// device name (`\\.\DISPLAY3`, as the capture lists monitors) and what
/// the driver calls itself.
pub struct VirtualMonitor {
    pub device: String,
    pub driver: String,
}

/// The attached monitors that no graphics card drives. A card's displays
/// are devices of the PCI bus; a virtual display driver's are made by
/// software (`ROOT\`, `SWD\`), which is what tells them apart. Remote
/// Desktop's own display is left out: it is the session's one screen, and
/// Remote Desktop sizes it.
pub fn virtual_monitors() -> Vec<VirtualMonitor> {
    let mut out = Vec::new();
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: `device` is a zeroed structure with its size set, which
        // is what the call fills.
        if !unsafe { EnumDisplayDevicesW(PCWSTR::null(), index, &mut device, 0) }.as_bool() {
            break;
        }
        if !device
            .StateFlags
            .contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP)
        {
            continue;
        }
        let id = text(&device.DeviceID).to_ascii_uppercase();
        let driver = text(&device.DeviceString);
        let software = id.starts_with("ROOT\\") || id.starts_with("SWD\\");
        if software && !id.contains("RDP") && !driver.contains("Remote Display") {
            out.push(VirtualMonitor {
                device: text(&device.DeviceName),
                driver,
            });
        }
    }
    out
}

/// Whether a screen can be made for a viewer here, and through what; or
/// why not.
pub fn offer() -> Result<String, String> {
    if windows_driver::present() {
        return Ok(
            "by adding a monitor of the device's size with Pace Remote's display driver".to_owned(),
        );
    }
    match virtual_monitors().first() {
        Some(found) => Ok(format!(
            "by giving the monitor of {} a mode of the device's size",
            found.driver
        )),
        None => Err(NO_DRIVER.to_owned()),
    }
}

/// Whether a screen can be added beside the monitors: only Pace Remote's
/// driver adds one. Without it a monitor the computer has is put in the
/// device's size, which is no screen beside anything.
pub fn beside_offer() -> pace_protocol::monitor::Offer {
    use pace_protocol::monitor::Offer;
    if windows_driver::present() {
        Offer::Yes
    } else {
        Offer::No(NO_DRIVER.to_owned())
    }
}

/// A monitor's corner on the desktop, by its device name. The monitor at
/// the origin is the primary one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Placed {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// The active display paths and modes, as Windows has them now.
fn read_config() -> anyhow::Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    let (mut paths, mut modes) = (0u32, 0u32);
    // SAFETY: the buffers are sized from GetDisplayConfigBufferSizes and
    // passed with their lengths.
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes)
            != ERROR_SUCCESS
        {
            bail!("Windows would not say how its monitors are arranged");
        }
        let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path_info.as_mut_ptr(),
            &mut modes,
            mode_info.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            bail!("Windows would not say how its monitors are arranged");
        }
        path_info.truncate(paths as usize);
        mode_info.truncate(modes as usize);
        Ok((path_info, mode_info))
    }
}

/// The device name of the desktop source a path shows.
fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Option<String> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    source.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    source.header.size = size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
    source.header.adapterId = path.sourceInfo.adapterId;
    source.header.id = path.sourceInfo.id;
    // SAFETY: the request is a local whose header gives its own size.
    (unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } == 0)
        .then(|| text(&source.viewGdiDeviceName))
}

/// The index of a path's source mode.
fn source_mode(path: &DISPLAYCONFIG_PATH_INFO) -> usize {
    // SAFETY: without `QDC_VIRTUAL_MODE_AWARE` this member is the one set.
    unsafe { path.sourceInfo.Anonymous.modeInfoIdx as usize }
}

/// Where each monitor is now.
fn places_now() -> anyhow::Result<Vec<Placed>> {
    let (paths, modes) = read_config()?;
    Ok(paths
        .iter()
        .filter_map(|path| {
            let mode = modes.get(source_mode(path))?;
            // SAFETY: a path's source index names a source mode.
            let at = unsafe { mode.Anonymous.sourceMode.position };
            Some(Placed {
                name: source_name(path)?,
                x: at.x,
                y: at.y,
            })
        })
        .collect())
}

/// One Screen on Windows, until dropped: every monitor but the one kept
/// left out of the desktop, and the kept one in the mode nearest the
/// viewer's shape when asked. Neither is saved to Windows' own record of
/// the layout, so putting it back is applying that record
/// ([`restore_database`]), which the watcher can do as well as the host.
pub struct One {
    guard: Option<Guard>,
}

impl Drop for One {
    fn drop(&mut self) {
        match restore_database() {
            Ok(()) => {
                if let Some(guard) = self.guard.take() {
                    guard.disarm();
                }
            }
            Err(e) => tracing::warn!("could not put the monitors back here: {e:#}"),
        }
    }
}

/// The desktop as Windows has it recorded for the monitors plugged in:
/// the person's own layout and modes, which One Screen never saves over.
pub fn restore_database() -> anyhow::Result<()> {
    // SAFETY: no paths or modes are passed with this flag.
    let applied = unsafe { SetDisplayConfig(None, None, SDC_APPLY | SDC_USE_DATABASE_CURRENT) };
    if applied != ERROR_SUCCESS.0 as i32 {
        bail!("Windows would not put its monitors back as recorded (code {applied})");
    }
    Ok(())
}

/// Keeps the monitor `keep` (its device name, `\\.\DISPLAY1`) alone,
/// at the desktop's corner, sized to `sized` when asked.
pub fn one_screen(
    keep: &str,
    sized: Option<(u32, u32)>,
) -> anyhow::Result<(One, Option<super::one::Sized>)> {
    use super::one::{Mode, nearest_mode};
    let (paths, mut modes) = read_config()?;
    let Some(kept) = paths
        .iter()
        .find(|p| source_name(p).as_deref() == Some(keep))
        .copied()
    else {
        return Err(
            anyhow::anyhow!("Windows lists no monitor {keep}").context(super::one::Why(
                "the monitor shown went away before the others were turned off".to_owned(),
            )),
        );
    };
    let guard = Some(
        Guard::arm(&Undo::WindowsDatabase)
            .context(super::one::Why(super::one::SAFETY_NET.to_owned()))?,
    );
    let one = One { guard };
    // A monitor made for another device (its second screen) stays as it is.
    let made = super::made::ids();
    let left: Vec<DISPLAYCONFIG_PATH_INFO> = paths
        .iter()
        .filter(|p| source_name(p).is_some_and(|name| name == keep || made.contains(&name)))
        .copied()
        .collect();
    if paths.len() > left.len() {
        if let Some(mode) = modes.get_mut(source_mode(&kept)) {
            // A path's source index names a source mode; the one desktop
            // left starts at the origin, as a primary monitor must.
            mode.Anonymous.sourceMode.position.x = 0;
            mode.Anonymous.sourceMode.position.y = 0;
        }
        // SAFETY: the paths and the modes they index came from
        // QueryDisplayConfig just above.
        let applied = unsafe {
            SetDisplayConfig(
                Some(&left),
                Some(&modes),
                SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
            )
        };
        if applied != ERROR_SUCCESS.0 as i32 {
            bail!("Windows would not leave its other monitors out (code {applied})");
        }
    }
    let sized = sized.map(|viewer| {
        let name = wide(keep);
        let mut all = Vec::new();
        let mut current = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        // SAFETY: `name` is NUL-terminated and the mode a zeroed structure
        // with its size set.
        unsafe {
            let _ = EnumDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                ENUM_DISPLAY_SETTINGS_MODE(u32::MAX), // ENUM_CURRENT_SETTINGS
                &mut current,
                ENUM_DISPLAY_SETTINGS_FLAGS(0),
            );
        }
        for index in 0.. {
            let mut mode = DEVMODEW {
                dmSize: size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: as above.
            let more = unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(name.as_ptr()),
                    ENUM_DISPLAY_SETTINGS_MODE(index),
                    &mut mode,
                    ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
            };
            if !more.as_bool() {
                break;
            }
            all.push(mode);
        }
        let listed: Vec<Mode<usize>> = all
            .iter()
            .enumerate()
            .map(|(i, m)| Mode {
                id: i,
                width: m.dmPelsWidth,
                height: m.dmPelsHeight,
            })
            .collect();
        let now = (current.dmPelsWidth, current.dmPelsHeight);
        let chosen = nearest_mode(&listed, now, viewer).map_err(str::to_owned)?;
        let mut mode = all[chosen.id];
        mode.dmFields |= DM_PELSWIDTH | DM_PELSHEIGHT;
        // SAFETY: `name` is NUL-terminated and `mode` came from the
        // monitor's own list. No flags: changed now, not saved.
        let changed = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), Some(&mode), None, CDS_TYPE(0), None)
        };
        if changed != DISP_CHANGE_SUCCESSFUL {
            return Err(format!(
                "Windows would not change its size (code {})",
                changed.0
            ));
        }
        Ok((chosen.width, chosen.height))
    });
    Ok((one, sized))
}

/// Puts each monitor named in `places` at its corner. Applied and not
/// saved: Windows' own record of the layout stays as the person left it.
pub fn apply_places(places: &[Placed]) -> anyhow::Result<()> {
    let (paths, mut modes) = read_config()?;
    for path in &paths {
        let Some(name) = source_name(path) else {
            continue;
        };
        if let (Some(place), Some(mode)) = (
            places.iter().find(|p| p.name == name),
            modes.get_mut(source_mode(path)),
        ) {
            // A path's source index names a source mode.
            mode.Anonymous.sourceMode.position.x = place.x;
            mode.Anonymous.sourceMode.position.y = place.y;
        }
    }
    // SAFETY: both slices came from QueryDisplayConfig just above.
    let applied = unsafe {
        SetDisplayConfig(
            Some(&paths),
            Some(&modes),
            SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES,
        )
    };
    if applied != ERROR_SUCCESS.0 as i32 {
        bail!("Windows would not change its monitors' layout (code {applied})");
    }
    Ok(())
}

/// Puts the desktop back after a host died holding a made screen: every
/// monitor's mode as Windows has it recorded, then each at its corner.
pub fn restore_after_host(places: &[Placed]) -> anyhow::Result<()> {
    for place in places {
        let name = wide(&place.name);
        // SAFETY: `name` is NUL-terminated; no mode means the one recorded
        // for this monitor, which nothing here has changed.
        let reset = unsafe {
            ChangeDisplaySettingsExW(PCWSTR(name.as_ptr()), None, None, CDS_TYPE(0), None)
        };
        if reset != DISP_CHANGE_SUCCESSFUL {
            bail!(
                "Windows would not put a monitor's mode back (code {})",
                reset.0
            );
        }
    }
    apply_places(places)
}

/// Puts the monitor `name` right of every other, level with the top of the
/// desktop, moving nothing else.
fn place_right(name: &str) -> anyhow::Result<()> {
    let (paths, modes) = read_config()?;
    let right = paths
        .iter()
        .filter(|path| source_name(path).as_deref() != Some(name))
        .filter_map(|path| {
            let mode = modes.get(source_mode(path))?;
            // SAFETY: a path's source index names a source mode.
            let source = unsafe { mode.Anonymous.sourceMode };
            Some(source.position.x + source.width as i32)
        })
        .max()
        .unwrap_or(0);
    apply_places(&[Placed {
        name: name.to_owned(),
        x: right,
        y: 0,
    }])
}

/// A monitor of the viewer's size, until dropped: one Pace Remote's driver
/// added, or another driver's monitor put in that mode.
pub struct Resized {
    /// The monitor's device name, which the capture shows.
    pub device: String,
    name: Vec<u16>,
    /// Every monitor's place before this one took the viewer's size,
    /// which is what a host that dies must leave.
    original: Vec<Placed>,
    /// While it is the primary monitor: the layout to go back to, and the
    /// watcher that puts it back if the host dies first.
    main: Option<(Vec<Placed>, Guard)>,
    /// The monitor our driver added, which goes when this is dropped.
    added: Option<windows_driver::Monitor>,
}

impl Resized {
    pub fn make(fit: Fit) -> anyhow::Result<Self> {
        // Where every monitor is before this one takes the viewer's size:
        // what a host that dies must leave.
        let original = places_now()?;
        if windows_driver::present() {
            let hz = REFRESH_HZ.load(Ordering::Relaxed);
            let monitor = windows_driver::Monitor::add(fit.width, fit.height, hz)?;
            // Right of the others, where the viewer is told it is. A
            // monitor left where Windows put it still works.
            if let Err(e) = place_right(&monitor.device) {
                tracing::warn!("the added monitor stays where Windows put it: {e:#}");
            }
            return Ok(Self {
                device: monitor.device.clone(),
                name: Vec::new(),
                original,
                main: None,
                added: Some(monitor),
            });
        }
        let found = virtual_monitors().into_iter().next().context(NO_DRIVER)?;
        let name = wide(&found.device);
        // The driver's mode of this size, at the highest rate it lists.
        let mut best: Option<DEVMODEW> = None;
        for index in 0.. {
            let mut mode = DEVMODEW {
                dmSize: size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            // SAFETY: `name` is NUL-terminated and `mode` is a zeroed
            // structure with its size set.
            let more = unsafe {
                EnumDisplaySettingsExW(
                    PCWSTR(name.as_ptr()),
                    ENUM_DISPLAY_SETTINGS_MODE(index),
                    &mut mode,
                    ENUM_DISPLAY_SETTINGS_FLAGS(0),
                )
            };
            if !more.as_bool() {
                break;
            }
            if (mode.dmPelsWidth, mode.dmPelsHeight) == (fit.width, fit.height)
                && best.is_none_or(|b| mode.dmDisplayFrequency > b.dmDisplayFrequency)
            {
                best = Some(mode);
            }
        }
        let Some(mut mode) = best else {
            bail!(
                "the monitor of {} has no {}x{} mode: add that size in the driver's own settings",
                found.driver,
                fit.width,
                fit.height
            );
        };
        mode.dmFields |= DM_PELSWIDTH | DM_PELSHEIGHT;
        // SAFETY: `name` is NUL-terminated and `mode` came from the
        // driver's own list. `CDS_FULLSCREEN` makes the change this
        // program's: Windows undoes it when the program ends.
        let changed = unsafe {
            ChangeDisplaySettingsExW(
                PCWSTR(name.as_ptr()),
                Some(&mode),
                None,
                CDS_FULLSCREEN,
                None,
            )
        };
        if changed != DISP_CHANGE_SUCCESSFUL {
            bail!(
                "Windows would not put the monitor of {} in a {}x{} mode (code {})",
                found.driver,
                fit.width,
                fit.height,
                changed.0
            );
        }
        tracing::info!(
            "gave the monitor of {} the viewer's size, {}x{}",
            found.driver,
            fit.width,
            fit.height
        );
        Ok(Self {
            device: found.device,
            name,
            original,
            main: None,
            added: None,
        })
    }

    /// Whether our driver added this monitor for the viewer, rather than
    /// it being one the computer already had.
    pub fn is_added(&self) -> bool {
        self.added.is_some()
    }

    /// Joins the desktop as its primary monitor, where the taskbar and new
    /// windows go, or as it was, beside the others. The primary monitor is
    /// the one at the origin, so every monitor moves by the same amount.
    pub fn join(&mut self, how: Join) -> anyhow::Result<()> {
        match how {
            Join::Main if self.main.is_none() => {
                let before = places_now()?;
                let at = before
                    .iter()
                    .find(|p| p.name == self.device)
                    .context("Windows no longer lists that monitor")?;
                if (at.x, at.y) == (0, 0) {
                    return Ok(());
                }
                let (dx, dy) = (at.x, at.y);
                let moved: Vec<Placed> = before
                    .iter()
                    .map(|p| Placed {
                        name: p.name.clone(),
                        x: p.x - dx,
                        y: p.y - dy,
                    })
                    .collect();
                // The way back is in the watcher's hands before anything
                // moves.
                let guard = Guard::arm(&Undo::WindowsLayout(self.original.clone()))?;
                match apply_places(&moved) {
                    Ok(()) => self.main = Some((before, guard)),
                    Err(e) => {
                        guard.disarm();
                        return Err(e);
                    }
                }
            }
            Join::Beside => {
                if let Some((before, guard)) = self.main.take() {
                    match apply_places(&before) {
                        Ok(()) => guard.disarm(),
                        // Dropped, the watcher tries once more.
                        Err(e) => return Err(e),
                    }
                }
            }
            Join::Main => {}
        }
        Ok(())
    }
}

impl Drop for Resized {
    fn drop(&mut self) {
        if let Err(e) = self.join(Join::Beside) {
            tracing::warn!("could not put the primary monitor back: {e:#}");
        }
        if self.added.is_some() {
            return; // Its own drop takes the monitor away.
        }
        // SAFETY: `name` is NUL-terminated; no mode means the one the
        // registry has, which is the one from before.
        unsafe {
            ChangeDisplaySettingsExW(PCWSTR(self.name.as_ptr()), None, None, CDS_TYPE(0), None)
        };
        tracing::info!("the monitor made the viewer's size is as it was");
    }
}

/// The computer's own monitors covered in black, until dropped.
pub struct Shield {
    thread: Option<std::thread::JoinHandle<()>>,
    id: u32,
}

/// A monitor's place on the desktop, in its pixels: left, top, width,
/// height.
pub type Place = (i32, i32, i32, i32);

/// Covers each of `monitors` with a black window that no capture sees.
pub fn shield(monitors: Vec<Place>) -> anyhow::Result<Shield> {
    if monitors.is_empty() {
        bail!("it has no monitor of its own to blank");
    }
    let count = monitors.len();
    let (told, hear) = std::sync::mpsc::channel::<Result<u32, String>>();
    // The windows live on a thread of their own, which answers their
    // messages until told to stop.
    let thread = std::thread::Builder::new()
        .name("privacy".into())
        .spawn(move || {
            let mut made = Vec::with_capacity(monitors.len());
            for &monitor in &monitors {
                match cover(monitor) {
                    Ok(window) => made.push(window),
                    Err(why) => {
                        // All or none: no monitor stays covered, and no
                        // message loop starts that nothing would end.
                        for window in made {
                            // SAFETY: made on this thread, destroyed once.
                            let _ = unsafe { DestroyWindow(window) };
                        }
                        let _ = told.send(Err(why));
                        return;
                    }
                }
            }
            // SAFETY: no arguments.
            let _ = told.send(Ok(unsafe { GetCurrentThreadId() }));
            let mut message = MSG::default();
            // SAFETY: `message` is this thread's own; the loop ends at
            // WM_QUIT, and the windows are destroyed with the thread.
            while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        })
        .context("cannot start the privacy screen's thread")?;
    match hear.recv() {
        Ok(Ok(id)) => {
            tracing::info!(
                "the privacy screen is on: {} covered",
                pace_protocol::text::count(count, "monitor")
            );
            Ok(Shield {
                thread: Some(thread),
                id,
            })
        }
        Ok(Err(why)) => {
            let _ = thread.join();
            bail!(why)
        }
        Err(_) => bail!("the privacy screen's thread ended before it could cover a monitor"),
    }
}

/// One black window over a monitor: on top of everything, taking no
/// input, and left out of every capture.
fn cover((left, top, width, height): Place) -> Result<HWND, String> {
    /// `SS_BLACKRECT`: the built-in static control filled with the frame
    /// color, which is black.
    const BLACK: u32 = 0x4;
    // SAFETY: a built-in class and constant strings; the window belongs to
    // the calling thread.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("STATIC"),
            w!("Pace Remote Privacy Screen"),
            WS_POPUP | WS_VISIBLE | WINDOW_STYLE(BLACK),
            left,
            top,
            width,
            height,
            None,
            None,
            None,
            None,
        )
    }
    .map_err(|e| format!("Windows would not make the window that covers a monitor: {e}"))?;
    // SAFETY: `window` was just made on this thread.
    unsafe {
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
        // Without this the viewer would see black too: refuse rather than
        // cover the picture.
        if let Err(e) = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) {
            let _ = DestroyWindow(window);
            return Err(format!(
                "this version of Windows cannot leave a window out of the picture it sends \
                 (Windows 10 version 2004 and later can): {e}"
            ));
        }
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
    Ok(window)
}

impl Drop for Shield {
    fn drop(&mut self) {
        // SAFETY: posts a message to the thread that owns the windows; it
        // ends its loop, and its windows go with it.
        let _ = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        tracing::info!("the privacy screen is off: the monitors show again");
    }
}
