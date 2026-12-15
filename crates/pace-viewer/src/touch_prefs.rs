//! A touchscreen laptop's touch settings, shared by the app's screen tabs
//! and the viewer's window: whether a touch lands where it is or steers
//! the pointer as a trackpad does, and the trackpad's own settings, as the
//! phones and tablets have them ("Touch and Trackpad" in their Settings).
//!
//! Both programs keep them in one file in the viewer's data folder
//! (`touch.json`), beside the touch controller's layouts
//! (`touch-controller.json`, kept by `pace_client::TouchGamepad`), so a
//! choice made in one is the other's too. A device with no touchscreen
//! never shows any of it.

use pace_client::touch::{GestureMode, GestureSettings};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file the settings are kept in, in the viewer's data folder.
pub const FILE: &str = "touch.json";

/// Pointer Speed: what a finger's movement is multiplied by in trackpad
/// mode, as on the phones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PointerSpeed {
    Slow,
    #[default]
    Normal,
    Fast,
    Fastest,
}

impl PointerSpeed {
    pub const ALL: [Self; 4] = [Self::Slow, Self::Normal, Self::Fast, Self::Fastest];

    pub fn name(self) -> &'static str {
        match self {
            Self::Slow => "Slow",
            Self::Normal => "Normal",
            Self::Fast => "Fast",
            Self::Fastest => "Fastest",
        }
    }

    pub fn factor(self) -> f64 {
        match self {
            Self::Slow => 0.7,
            Self::Normal => 1.0,
            Self::Fast => 1.4,
            Self::Fastest => 1.9,
        }
    }
}

/// What a person chose for this device's touchscreen.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TouchPrefs {
    /// The touchscreen is a trackpad: one finger steers the pointer. Off
    /// (the default on a desktop), a touch lands where it is, as the
    /// system's own pointer does.
    pub trackpad: bool,
    pub pointer_speed: PointerSpeed,
    /// The content follows the fingers.
    pub natural_scrolling: bool,
    /// In trackpad mode, tap, then touch again and move to drag.
    pub tap_and_drag: bool,
    /// In trackpad mode, three fingers moving hold the button down.
    pub three_finger_drag: bool,
    /// A touch has reached one of the programs on this device: it has a
    /// touchscreen, whatever the system said.
    pub touchscreen: bool,
}

impl Default for TouchPrefs {
    fn default() -> Self {
        Self {
            trackpad: false,
            pointer_speed: PointerSpeed::Normal,
            natural_scrolling: true,
            tap_and_drag: true,
            three_finger_drag: true,
            touchscreen: false,
        }
    }
}

impl TouchPrefs {
    /// The settings kept in `dir`, the viewer's data folder; the defaults
    /// when there are none.
    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Keeps them in `dir`: written beside and renamed, so the other
    /// program never reads half a file.
    pub fn save(&self, dir: &Path) {
        let Ok(bytes) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let _ = std::fs::create_dir_all(dir);
        let beside = dir.join(format!("{FILE}.new"));
        if std::fs::write(&beside, bytes).is_ok() {
            let _ = std::fs::rename(&beside, dir.join(FILE));
        }
    }

    /// Changes them as the other program may have left them, and keeps
    /// the result.
    pub fn change(dir: &Path, change: impl FnOnce(&mut Self)) -> Self {
        let mut prefs = Self::load(dir);
        change(&mut prefs);
        prefs.save(dir);
        prefs
    }

    /// The gestures' settings for a picture: `units_per_point` of the
    /// touches' units to a point, and whether a pinch zooms it.
    pub fn gestures(&self, units_per_point: f64, zoomable: bool) -> GestureSettings {
        GestureSettings {
            mode: if self.trackpad {
                GestureMode::Trackpad
            } else {
                GestureMode::Direct
            },
            units_per_point,
            pointer_speed: self.pointer_speed.factor(),
            natural_scrolling: self.natural_scrolling,
            tap_and_drag: self.tap_and_drag,
            three_finger_drag: self.three_finger_drag,
            zoomable,
            picks_monitors: false,
            edge_swipes: false,
        }
    }

    /// Whether this device has a touchscreen: the system says so, or a
    /// touch has arrived.
    pub fn has_touchscreen(&self) -> bool {
        self.touchscreen || system_touchscreen()
    }
}

/// The words the touch controller and the trackpad say, the same in the
/// app's tabs and the viewer's window, and as the phones say them.
pub mod words {
    pub const TRACKPAD: &str = "Trackpad";
    pub const TOUCH_CONTROLLER: &str = "Touch Controller";
    pub const EDIT_LAYOUT: &str = "Edit Layout";
    pub const RESET_LAYOUT: &str = "Reset Layout";
    pub const SMALLER: &str = "Smaller";
    pub const LARGER: &str = "Larger";
    pub const DONE: &str = "Done";
    /// The edit bar's hint, before a control is picked and after.
    pub const EDIT_HINT: &str = "Drag a control to move it";
    pub const EDIT_HINT_PICKED: &str = "Drag to move it. Pinch to size it.";
}

/// Whether the system knows of a touchscreen on this device.
pub fn system_touchscreen() -> bool {
    use std::sync::OnceLock;
    static SEEN: OnceLock<bool> = OnceLock::new();
    *SEEN.get_or_init(system_touchscreen_now)
}

/// Linux: udev marks each touchscreen's event device, in its database.
#[cfg(target_os = "linux")]
fn system_touchscreen_now() -> bool {
    let Ok(entries) = std::fs::read_dir("/run/udev/data") else {
        return false;
    };
    entries.flatten().any(|e| {
        // Input event devices are character devices of major 13.
        e.file_name().to_string_lossy().starts_with("c13:")
            && std::fs::read_to_string(e.path())
                .is_ok_and(|text| text.lines().any(|l| l == "E:ID_INPUT_TOUCHSCREEN=1"))
    })
}

/// Windows: how many touches its digitizers take at once.
#[cfg(windows)]
fn system_touchscreen_now() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_MAXIMUMTOUCHES};
    // SAFETY: a plain query with no pointers.
    unsafe { GetSystemMetrics(SM_MAXIMUMTOUCHES) > 0 }
}

/// A Mac: whether a screen takes touch (macOS 27 and later, a Mac with a
/// touch display or an iPad in Sidecar).
#[cfg(target_os = "macos")]
fn system_touchscreen_now() -> bool {
    crate::mac_touch::screen_has_touch()
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn system_touchscreen_now() -> bool {
    false
}
