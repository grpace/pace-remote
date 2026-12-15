//! The tray's mark, as `brand/build.py` draws it (`brand/icon/tray/`).
//!
//! Linux and Windows show the tile with the p, whose counter is lit while
//! someone is connected: their panels have no template images, and the
//! tile reads on a light or a dark one. A Mac shows the bare p as a
//! template, so the menu bar colors it, and lays the lit counter over it
//! as a layer of its own: a template cannot hold a color.

use pace_brand::tray;
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// A picture's pixels: straight-alpha RGBA, row by row.
pub struct Picture {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn decode(data: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::Rgb => pixels
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        _ => return None,
    };
    Some(Picture {
        rgba,
        width: info.width,
        height: info.height,
    })
}

/// The tile at `side` pixels, or the next size the kit draws.
pub fn tile(side: u32, connected: bool) -> Option<Picture> {
    let side = tray::SIDES
        .into_iter()
        .find(|s| *s >= side)
        .unwrap_or(tray::SIDES[tray::SIDES.len() - 1]);
    decode(tray::png(side, connected)?)
}

/// The size to give the panel.
#[cfg(target_os = "linux")]
fn panel_side() -> u32 {
    // One picture goes over StatusNotifierItem. Plasma's icons are 22, or
    // 44 on a 2x screen, and the kit's 44 is its 22 doubled.
    44
}

/// The size the taskbar draws a small icon at, for its own screen's scale.
#[cfg(windows)]
fn panel_side() -> u32 {
    use windows::{
        Win32::UI::{
            HiDpi::{GetDpiForSystem, GetDpiForWindow},
            WindowsAndMessaging::FindWindowW,
        },
        core::w,
    };
    // SAFETY: a constant class name, and a window handle that is only
    // asked its scale; a window gone by then answers 0.
    let dpi = unsafe {
        let taskbar = FindWindowW(w!("Shell_TrayWnd"), None)
            .map(|window| GetDpiForWindow(window))
            .unwrap_or(0);
        if taskbar > 0 {
            taskbar
        } else {
            GetDpiForSystem()
        }
    };
    (16 * dpi.max(96)).div_ceil(96)
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn pace_sign_set_lamp(
        status_item: *const std::ffi::c_void,
        rgba: *const u8,
        side: usize,
        scale: f64,
    );
}

fn icon(picture: Picture) -> Option<Icon> {
    Icon::from_rgba(picture.rgba, picture.width, picture.height).ok()
}

/// Gives a new icon its picture.
pub fn attach(builder: TrayIconBuilder, connected: bool) -> TrayIconBuilder {
    #[cfg(target_os = "macos")]
    {
        let _ = connected;
        match decode(tray::MENU_BAR).and_then(icon) {
            Some(picture) => builder.with_icon_templated(picture),
            None => builder,
        }
    }
    #[cfg(not(target_os = "macos"))]
    match tile(panel_side(), connected).and_then(icon) {
        Some(picture) => builder.with_icon(picture),
        None => builder,
    }
}

/// What a Mac's new icon needs once it exists: its lamp, a layer on the
/// status item.
pub fn finish(icon: &TrayIcon, connected: bool) {
    #[cfg(target_os = "macos")]
    show(icon, connected);
    #[cfg(not(target_os = "macos"))]
    let _ = (icon, connected);
}

/// Shows the icon plain, or with its counter lit.
pub fn show(tray: &TrayIcon, connected: bool) {
    #[cfg(target_os = "macos")]
    {
        let Some(item) = tray.ns_status_item() else {
            return;
        };
        let raw = std::ptr::from_ref(&*item).cast::<std::ffi::c_void>();
        let lamp = connected.then(|| decode(tray::MENU_BAR_LAMP)).flatten();
        let (pixels, side) = lamp.as_ref().map_or((std::ptr::null(), 0), |p| {
            (p.rgba.as_ptr(), p.width as usize)
        });
        // SAFETY: on the main thread, where the icon lives. `raw` is the
        // status item `item` holds for this call, and `pixels` is null or
        // `side` squared RGBA pixels, which the shim copies.
        unsafe { pace_sign_set_lamp(raw, pixels, side, 2.0) };
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(picture) = tile(panel_side(), connected).and_then(icon) {
        let _ = tray.set_icon(Some(picture));
    }
}
