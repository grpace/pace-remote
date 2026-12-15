//! Typed text on Wayland, by the desk's own keyboard layout.
//!
//! The portal can type a keysym directly, but KWin applies the Shift a
//! keysym needs one character late (6.8, run on its virtual backend: "Aa"
//! arrives as "aA", and Shift can stay held), so the host does what it does
//! on X11: it finds the key and modifiers that make each character in the
//! layout and presses those by key code. The layout is the keymap the
//! compositor hands every Wayland client, read with libxkbcommon, which is
//! loaded at run time (it is on every Wayland desktop) rather than linked.
//!
//! Only the first layout of the keymap is used. A character no key of it
//! makes takes another road on each desktop: KWin types it from the
//! portal's keysym call, by loading a keymap with that keysym for the
//! moment; on wlroots the host gives a virtual keyboard a keymap of its own
//! ([`keymap_with_char`]); Mutter drops it, and offers no way to load one.

use std::{
    collections::HashMap,
    ffi::{CStr, c_char, c_int, c_void},
    sync::OnceLock,
};

/// The modifiers a key needs, as Linux key codes to hold.
pub const LEFT_SHIFT: i32 = 42;
/// AltGr: ISO_Level3_Shift on the layouts that have a third level.
pub const RIGHT_ALT: i32 = 100;

/// A character's key: its Linux key code and whether Shift and AltGr are
/// held for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stroke {
    pub code: i32,
    pub shift: bool,
    pub altgr: bool,
}

type ContextNew = unsafe extern "C" fn(c_int) -> *mut c_void;
type ContextUnref = unsafe extern "C" fn(*mut c_void);
type KeymapNewFromString =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, c_int) -> *mut c_void;
type KeymapNewFromNames = unsafe extern "C" fn(*mut c_void, *const RuleNames, c_int) -> *mut c_void;
type KeymapUnref = unsafe extern "C" fn(*mut c_void);
type KeymapKeycode = unsafe extern "C" fn(*mut c_void) -> u32;
type NumLevels = unsafe extern "C" fn(*mut c_void, u32, u32) -> u32;
type SymsByLevel = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *mut *const u32) -> c_int;
type ModsForLevel = unsafe extern "C" fn(*mut c_void, u32, u32, u32, *mut u32, usize) -> usize;
type ModIndex = unsafe extern "C" fn(*mut c_void, *const c_char) -> u32;
type Utf32ToKeysym = unsafe extern "C" fn(u32) -> u32;
type KeymapAsString = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_char;
type StateNew = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type StateUnref = unsafe extern "C" fn(*mut c_void);
type StateUpdateKey = unsafe extern "C" fn(*mut c_void, u32, c_int) -> c_int;
type StateSerialize = unsafe extern "C" fn(*mut c_void, c_int) -> u32;

/// `struct xkb_rule_names`: the names a layout goes by in the system's
/// settings.
#[repr(C)]
struct RuleNames {
    rules: *const c_char,
    model: *const c_char,
    layout: *const c_char,
    variant: *const c_char,
    options: *const c_char,
}

struct Xkb {
    context_new: ContextNew,
    context_unref: ContextUnref,
    keymap_new_from_string: KeymapNewFromString,
    keymap_new_from_names: KeymapNewFromNames,
    keymap_unref: KeymapUnref,
    min_keycode: KeymapKeycode,
    max_keycode: KeymapKeycode,
    num_levels: NumLevels,
    syms_by_level: SymsByLevel,
    mods_for_level: ModsForLevel,
    mod_index: ModIndex,
    utf32_to_keysym: Utf32ToKeysym,
    keymap_as_string: KeymapAsString,
    state_new: StateNew,
    state_unref: StateUnref,
    state_update_key: StateUpdateKey,
    state_serialize_mods: StateSerialize,
    state_serialize_layout: StateSerialize,
}

impl Xkb {
    /// Loads libxkbcommon once per process; the handle is never closed.
    fn get() -> Result<&'static Xkb, String> {
        static XKB: OnceLock<Result<Xkb, String>> = OnceLock::new();
        XKB.get_or_init(|| {
            // SAFETY: dlopen and dlsym take NUL-terminated names; each
            // symbol is cast to the signature <xkbcommon/xkbcommon.h>
            // declares for it.
            unsafe {
                let lib = libc::dlopen(c"libxkbcommon.so.0".as_ptr(), libc::RTLD_NOW);
                if lib.is_null() {
                    return Err("libxkbcommon.so.0 is not installed".to_owned());
                }
                let sym = |name: &CStr| {
                    let f = libc::dlsym(lib, name.as_ptr());
                    if f.is_null() {
                        Err(format!("libxkbcommon has no {}", name.to_string_lossy()))
                    } else {
                        Ok(f)
                    }
                };
                use std::mem::transmute as t;
                Ok(Xkb {
                    context_new: t::<*mut c_void, ContextNew>(sym(c"xkb_context_new")?),
                    context_unref: t::<*mut c_void, ContextUnref>(sym(c"xkb_context_unref")?),
                    keymap_new_from_string: t::<*mut c_void, KeymapNewFromString>(sym(
                        c"xkb_keymap_new_from_string",
                    )?),
                    keymap_new_from_names: t::<*mut c_void, KeymapNewFromNames>(sym(
                        c"xkb_keymap_new_from_names",
                    )?),
                    keymap_unref: t::<*mut c_void, KeymapUnref>(sym(c"xkb_keymap_unref")?),
                    min_keycode: t::<*mut c_void, KeymapKeycode>(sym(c"xkb_keymap_min_keycode")?),
                    max_keycode: t::<*mut c_void, KeymapKeycode>(sym(c"xkb_keymap_max_keycode")?),
                    num_levels: t::<*mut c_void, NumLevels>(sym(c"xkb_keymap_num_levels_for_key")?),
                    syms_by_level: t::<*mut c_void, SymsByLevel>(sym(
                        c"xkb_keymap_key_get_syms_by_level",
                    )?),
                    mods_for_level: t::<*mut c_void, ModsForLevel>(sym(
                        c"xkb_keymap_key_get_mods_for_level",
                    )?),
                    mod_index: t::<*mut c_void, ModIndex>(sym(c"xkb_keymap_mod_get_index")?),
                    utf32_to_keysym: t::<*mut c_void, Utf32ToKeysym>(sym(c"xkb_utf32_to_keysym")?),
                    keymap_as_string: t::<*mut c_void, KeymapAsString>(sym(
                        c"xkb_keymap_get_as_string",
                    )?),
                    state_new: t::<*mut c_void, StateNew>(sym(c"xkb_state_new")?),
                    state_unref: t::<*mut c_void, StateUnref>(sym(c"xkb_state_unref")?),
                    state_update_key: t::<*mut c_void, StateUpdateKey>(sym(
                        c"xkb_state_update_key",
                    )?),
                    state_serialize_mods: t::<*mut c_void, StateSerialize>(sym(
                        c"xkb_state_serialize_mods",
                    )?),
                    state_serialize_layout: t::<*mut c_void, StateSerialize>(sym(
                        c"xkb_state_serialize_layout",
                    )?),
                })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
    }
}

/// The keysym XKB names for a character (`€` is EuroSign, not the
/// Unicode keysym), when it differs from the plain mapping.
pub fn keysym_for_char(c: char) -> Option<u32> {
    let xkb = Xkb::get().ok()?;
    // SAFETY: a pure function of its argument.
    let keysym = unsafe { (xkb.utf32_to_keysym)(c as u32) };
    (keysym != 0).then_some(keysym)
}

/// `keymap` with a key that types `c`, and that key's Linux key code: for a
/// character no key of the layout makes, on a compositor that takes a
/// keymap from a virtual keyboard. The key is one the keymap names and
/// gives no symbols, in the range X clients can see too; failing that, a
/// new one above it. `None` when there is neither, or the result does not
/// compile to a keymap that types it.
pub fn keymap_with_char(keymap: &str, c: char) -> Option<(String, i32)> {
    let keycodes = keymap.find("xkb_keycodes")?;
    let keycodes_end = keycodes + keymap[keycodes..].find("\n};")?;
    let symbols = keymap.find("xkb_symbols")?;
    let symbols_end = symbols + keymap[symbols..].find("\n};")?;
    let number = |line: &str| -> Option<u32> {
        line.split('=')
            .nth(1)?
            .trim()
            .trim_end_matches(';')
            .parse()
            .ok()
    };
    let section = &keymap[keycodes..keycodes_end];
    let maximum = section
        .lines()
        .find(|l| l.trim_start().starts_with("maximum"))
        .and_then(number)?;
    // Every key the keymap names, by its code.
    let named: HashMap<u32, &str> = section
        .lines()
        .map(str::trim_start)
        .filter(|l| l.starts_with('<'))
        .filter_map(|l| Some((number(l)?, l.split('>').next()?.trim_start_matches('<'))))
        .collect();
    let bound = &keymap[symbols..symbols_end];
    let spare = (200..=maximum.min(255))
        .rev()
        .filter_map(|code| Some((code, *named.get(&code)?)))
        .find(|(_, name)| !bound.contains(&format!("key <{name}>")));
    let symbol = |name: &str| format!("\n\tkey <{name}> {{ [ U{:04X} ] }};", c as u32);
    let (text, code) = match spare {
        Some((code, name)) => (
            format!(
                "{}{}{}",
                &keymap[..symbols_end],
                symbol(name),
                &keymap[symbols_end..],
            ),
            code,
        ),
        None => {
            let code = (256..=maximum).rev().find(|n| !named.contains_key(n))?;
            (
                format!(
                    "{}\n\t<PACE> = {code};{}{}{}",
                    &keymap[..keycodes_end],
                    &keymap[keycodes_end..symbols_end],
                    symbol("PACE"),
                    &keymap[symbols_end..],
                ),
                code,
            )
        }
    };
    let evdev = code as i32 - 8;
    strokes(&text)
        .ok()?
        .values()
        .any(|s| s.code == evdev && !s.shift && !s.altgr)
        .then_some((text, evdev))
}

/// Every keysym the first layout of `keymap` (XKB text, as a compositor
/// sends it) can type, with the key that types it. The plainest way wins:
/// no modifier over Shift over AltGr.
pub fn strokes(keymap: &str) -> Result<HashMap<u32, Stroke>, String> {
    let xkb = Xkb::get()?;
    let text = std::ffi::CString::new(keymap.trim_end_matches('\0'))
        .map_err(|_| "the compositor's keymap has a NUL inside".to_owned())?;
    // SAFETY: plain libxkbcommon calls on objects created here and released
    // at the end; the out-pointers are locals.
    unsafe {
        let context = (xkb.context_new)(0);
        if context.is_null() {
            return Err("cannot start libxkbcommon".to_owned());
        }
        // XKB_KEYMAP_FORMAT_TEXT_V1, no flags.
        let keymap = (xkb.keymap_new_from_string)(context, text.as_ptr(), 1, 0);
        if keymap.is_null() {
            (xkb.context_unref)(context);
            return Err("libxkbcommon cannot read the compositor's keymap".to_owned());
        }
        let found = scan(xkb, keymap);
        (xkb.keymap_unref)(keymap);
        (xkb.context_unref)(context);
        Ok(found)
    }
}

/// The same for a layout named as the system's settings name it
/// (`localectl`): layout, variant, model and options, each empty for the
/// default. For typing where no compositor hands over a keymap: the login
/// screen, through a keyboard of the service's own.
pub fn strokes_for_names(names: &[String; 4]) -> Result<HashMap<u32, Stroke>, String> {
    let xkb = Xkb::get()?;
    let c = |text: &str| {
        std::ffi::CString::new(text).map_err(|_| "a layout name has a NUL inside".to_owned())
    };
    // Only the first of several layouts is typed with.
    let first = |text: &str| text.split(',').next().unwrap_or("").to_owned();
    let (layout, variant) = (c(&first(&names[0]))?, c(&first(&names[1]))?);
    let (model, options) = (c(&names[2])?, c(&names[3])?);
    let rules = RuleNames {
        rules: std::ptr::null(),
        model: model.as_ptr(),
        layout: layout.as_ptr(),
        variant: variant.as_ptr(),
        options: options.as_ptr(),
    };
    // SAFETY: plain libxkbcommon calls on objects created here and released
    // at the end; `rules` points at strings that outlive the call.
    unsafe {
        let context = (xkb.context_new)(0);
        if context.is_null() {
            return Err("cannot start libxkbcommon".to_owned());
        }
        let keymap = (xkb.keymap_new_from_names)(context, &rules, 0);
        if keymap.is_null() {
            (xkb.context_unref)(context);
            return Err(format!(
                "libxkbcommon has no keyboard layout named {:?}",
                names[0]
            ));
        }
        let found = scan(xkb, keymap);
        (xkb.keymap_unref)(keymap);
        (xkb.context_unref)(context);
        Ok(found)
    }
}

/// The keymap of the system's default layout, as XKB text: for a virtual
/// keyboard on a compositor that has no keyboard of its own to copy one from
/// (a computer with nothing plugged in).
pub fn default_keymap() -> Result<String, String> {
    let xkb = Xkb::get()?;
    let empty = c"";
    let rules = RuleNames {
        rules: std::ptr::null(),
        model: empty.as_ptr(),
        layout: empty.as_ptr(),
        variant: empty.as_ptr(),
        options: empty.as_ptr(),
    };
    // SAFETY: plain libxkbcommon calls on objects created and released here;
    // the string it returns is copied, then freed as its documentation says.
    unsafe {
        let context = (xkb.context_new)(0);
        if context.is_null() {
            return Err("cannot start libxkbcommon".to_owned());
        }
        let keymap = (xkb.keymap_new_from_names)(context, &rules, 0);
        if keymap.is_null() {
            (xkb.context_unref)(context);
            return Err("libxkbcommon has no default keyboard layout".to_owned());
        }
        let text = (xkb.keymap_as_string)(keymap, 1);
        let out = if text.is_null() {
            Err("libxkbcommon cannot write out the keymap".to_owned())
        } else {
            let copied = CStr::from_ptr(text).to_string_lossy().into_owned();
            libc::free(text.cast());
            Ok(copied)
        };
        (xkb.keymap_unref)(keymap);
        (xkb.context_unref)(context);
        out
    }
}

/// Which modifiers are in effect, followed key by key. A virtual keyboard
/// must tell the compositor its modifiers itself: the compositor does not
/// work them out from its keys.
pub struct KeyState {
    context: *mut c_void,
    keymap: *mut c_void,
    state: *mut c_void,
    xkb: &'static Xkb,
}

// SAFETY: the three objects belong to this value alone and libxkbcommon keeps
// no thread affinity; `&mut self` keeps their use to one thread at a time.
unsafe impl Send for KeyState {}

/// Depressed, latched, locked modifiers and the layout, as
/// `zwp_virtual_keyboard_v1.modifiers` takes them.
pub type Mods = (u32, u32, u32, u32);

impl KeyState {
    pub fn new(keymap: &str) -> Result<Self, String> {
        let xkb = Xkb::get()?;
        let text = std::ffi::CString::new(keymap.trim_end_matches('\0'))
            .map_err(|_| "the keymap has a NUL inside".to_owned())?;
        // SAFETY: plain libxkbcommon calls; what is created is kept in the
        // value, which releases it, or released here on failure.
        unsafe {
            let context = (xkb.context_new)(0);
            if context.is_null() {
                return Err("cannot start libxkbcommon".to_owned());
            }
            let map = (xkb.keymap_new_from_string)(context, text.as_ptr(), 1, 0);
            if map.is_null() {
                (xkb.context_unref)(context);
                return Err("libxkbcommon cannot read the keymap".to_owned());
            }
            let state = (xkb.state_new)(map);
            if state.is_null() {
                (xkb.keymap_unref)(map);
                (xkb.context_unref)(context);
                return Err("libxkbcommon cannot follow the keymap".to_owned());
            }
            Ok(Self {
                context,
                keymap: map,
                state,
                xkb,
            })
        }
    }

    /// Takes a Linux key code going down or up, and returns the modifiers
    /// now.
    pub fn key(&mut self, code: u32, down: bool) -> Mods {
        const DEPRESSED: c_int = 1 << 0;
        const LATCHED: c_int = 1 << 1;
        const LOCKED: c_int = 1 << 2;
        const LAYOUT_EFFECTIVE: c_int = 1 << 7;
        // SAFETY: `state` is live for as long as this value; XKB key codes
        // are Linux's plus 8; XKB_KEY_UP is 0 and XKB_KEY_DOWN is 1.
        unsafe {
            (self.xkb.state_update_key)(self.state, code + 8, down as c_int);
            (
                (self.xkb.state_serialize_mods)(self.state, DEPRESSED),
                (self.xkb.state_serialize_mods)(self.state, LATCHED),
                (self.xkb.state_serialize_mods)(self.state, LOCKED),
                (self.xkb.state_serialize_layout)(self.state, LAYOUT_EFFECTIVE),
            )
        }
    }
}

impl Drop for KeyState {
    fn drop(&mut self) {
        // SAFETY: each is released once, here, in the reverse of its making.
        unsafe {
            (self.xkb.state_unref)(self.state);
            (self.xkb.keymap_unref)(self.keymap);
            (self.xkb.context_unref)(self.context);
        }
    }
}

/// Whether a Linux key code is one of the numeric keypad's.
fn keypad(code: i32) -> bool {
    matches!(code, 55 | 71..=83 | 96 | 98 | 117 | 118 | 121 | 179 | 180)
}

/// Every keysym the first layout of `keymap` can type, with its key.
///
/// # Safety
/// `keymap` must be a live keymap of `xkb`.
unsafe fn scan(xkb: &Xkb, keymap: *mut c_void) -> HashMap<u32, Stroke> {
    // SAFETY: the caller's contract; the out-pointers are locals.
    unsafe {
        let bit = |name: &CStr| match (xkb.mod_index)(keymap, name.as_ptr()) {
            u32::MAX => 0,
            i => 1u32 << i,
        };
        let shift = bit(c"Shift");
        // AltGr is the real modifier Mod5 on the usual layouts.
        let altgr = bit(c"Mod5") | bit(c"LevelThree");
        let mut found: HashMap<u32, Stroke> = HashMap::new();
        for keycode in (xkb.min_keycode)(keymap)..=(xkb.max_keycode)(keymap) {
            let Some(code) = keycode.checked_sub(8) else {
                continue;
            };
            for level in 0..(xkb.num_levels)(keymap, keycode, 0) {
                let mut masks = [0u32; 8];
                let n = (xkb.mods_for_level)(keymap, keycode, 0, level, masks.as_mut_ptr(), 8);
                // The first way to reach the level that needs only Shift
                // and AltGr.
                let Some(&mask) = masks[..n.min(8)]
                    .iter()
                    .find(|&&m| m & !(shift | altgr) == 0)
                else {
                    continue;
                };
                let stroke = Stroke {
                    code: code as i32,
                    shift: mask & shift != 0,
                    altgr: mask & altgr != 0,
                };
                let mut syms = std::ptr::null();
                let count = (xkb.syms_by_level)(keymap, keycode, 0, level, &mut syms);
                if count != 1 || syms.is_null() {
                    continue;
                }
                let keysym = *syms;
                // The main keys before the keypad's: `*`, `+`, `(` and `)`
                // are on both, and a terminal in keypad mode reads a
                // keypad key as a command rather than a character.
                let cost =
                    |s: &Stroke| s.shift as u8 + 2 * s.altgr as u8 + 4 * keypad(s.code) as u8;
                if found
                    .get(&keysym)
                    .is_none_or(|old| cost(&stroke) < cost(old))
                {
                    found.insert(keysym, stroke);
                }
            }
        }
        found
    }
}
