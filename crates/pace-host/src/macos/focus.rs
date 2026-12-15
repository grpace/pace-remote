//! Focus hints on a Mac, from the Accessibility API: the permission the
//! host already holds to type. macOS tells no other process when the focus
//! moves without one observer per application, so the watcher reads the
//! focused element a few times a second.

use super::{display_geometry, displays};
use crate::{
    focus::Focused,
    platform::{FocusWatcher, Screen},
};
use std::{
    ffi::{CStr, c_char, c_int},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

unsafe extern "C" {
    fn pace_focus_read(
        role: *mut c_char,
        role_len: usize,
        subrole: *mut c_char,
        subrole_len: usize,
        settable: *mut c_int,
        rect: *mut f64,
        has_rect: *mut c_int,
        id: *mut u64,
    ) -> c_int;
}

const POLL: Duration = Duration::from_millis(250);

pub struct MacFocus;

/// Points on the global display space to the desktop's pixels, by the
/// display under the middle of the rectangle.
fn to_desktop([x, y, w, h]: [f64; 4]) -> Option<[i32; 4]> {
    let (mx, my) = (x + w / 2.0, y + h / 2.0);
    for monitor in displays() {
        let Ok(id) = monitor.id.parse::<u32>() else {
            continue;
        };
        let (b, scale) = display_geometry(id);
        let inside = mx >= b.origin.x
            && my >= b.origin.y
            && mx < b.origin.x + b.size.width
            && my < b.origin.y + b.size.height;
        if inside {
            return Some([
                monitor.x + ((x - b.origin.x) * scale).round() as i32,
                monitor.y + ((y - b.origin.y) * scale).round() as i32,
                (w * scale).round() as i32,
                (h * scale).round() as i32,
            ]);
        }
    }
    None
}

/// The focused element now: `None` when nothing has the focus.
fn read(field: &mut (u64, u32)) -> anyhow::Result<Option<Focused>> {
    let mut role = [0 as c_char; 64];
    let mut subrole = [0 as c_char; 64];
    let (mut settable, mut has_rect) = (0, 0);
    let mut rect = [0f64; 4];
    let mut id = 0u64;
    // SAFETY: each buffer is writable for the length passed, `rect` holds
    // the four values the shim writes, and the rest are locals.
    let got = unsafe {
        pace_focus_read(
            role.as_mut_ptr(),
            role.len(),
            subrole.as_mut_ptr(),
            subrole.len(),
            &mut settable,
            rect.as_mut_ptr(),
            &mut has_rect,
            &mut id,
        )
    };
    match got {
        1 => {}
        -1 => anyhow::bail!("this program lacks the Accessibility permission"),
        _ => return Ok(None),
    }
    // SAFETY: the shim NUL-terminates both within their buffers.
    let (role, subrole) = unsafe {
        (
            CStr::from_ptr(role.as_ptr()).to_string_lossy(),
            CStr::from_ptr(subrole.as_ptr()).to_string_lossy(),
        )
    };
    // A text area counts even when its value is not settable: Terminal's
    // is not, and it takes typing all the same.
    let editable = match role.as_ref() {
        "AXTextArea" => true,
        "AXTextField" | "AXComboBox" => settable != 0,
        _ => false,
    };
    if id != field.0 {
        *field = (id, field.1.wrapping_add(1));
    }
    Ok(Some(Focused {
        editable,
        password: subrole == "AXSecureTextField",
        field: field.1,
        rect: (editable && has_rect != 0)
            .then(|| to_desktop(rect))
            .flatten(),
    }))
}

impl FocusWatcher for MacFocus {
    fn for_screen(_: &Screen) -> anyhow::Result<Self> {
        Ok(Self)
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Focused) -> bool) -> anyhow::Result<()> {
        let mut field = (0, 0);
        let mut last: Option<Focused> = None;
        while !stop.load(Ordering::Relaxed) {
            let now = read(&mut field)?.unwrap_or(Focused {
                editable: false,
                password: false,
                field: field.1,
                rect: None,
            });
            if last.as_ref() != Some(&now) {
                if !send(now.clone()) {
                    return Ok(());
                }
                last = Some(now);
            }
            std::thread::sleep(POLL);
        }
        Ok(())
    }
}
