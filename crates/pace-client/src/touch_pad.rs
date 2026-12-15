//! The touch gamepad: a controller drawn over the picture, for a phone or
//! tablet with no controller to hand. The apps draw it and hand it the
//! fingers that land on it; where each control goes and what each one sends
//! is here, so it is the same on every device.
//!
//! It is one more controller to the host (the session's `gamepad::Hub`), in
//! the lowest free slot. A real controller that arrives in that slot takes
//! it, and the pad sends nothing more.
//!
//! The view holding the pad takes a touch only where [`TouchGamepad::hit`]
//! says a control is: every other finger stays on the picture beneath, with
//! the gestures of `touch.rs`, which never see a finger on the pad.
//!
//! A person can put each control where they want it and size it
//! ([`TouchGamepad::begin_edit`]). What they chose is kept here too, in one
//! file in the device's data folder, for each way the device is held: a
//! layout made holding a phone sideways is not the one for holding it
//! upright. While the layout is edited the pad sends the host nothing, and
//! takes every finger, so none reaches the computer.

use crate::{
    ControllerState, Session,
    touch::{RawTouch, TouchPhase},
};
use pace_network::lock::Locked;
use pace_protocol::gamepad::buttons as b;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// What kind of control it is, so an app draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PadControlKind {
    /// A round button.
    Button,
    /// A wide button: Back, Start, the shoulders and triggers.
    Pill,
    /// The four-way pad.
    DPad,
    /// A thumbstick, with its knob.
    Stick,
}

/// One control, in the view's points.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PadControl {
    /// Its number in [`PadLive::pressed`].
    pub id: u8,
    /// What it is: a button, the D-pad, a stick.
    pub kind: PadControlKind,
    /// What is written on it; empty for a stick or the D-pad.
    pub label: String,
    /// Left, top, width and height.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
    /// Of the two sticks, the right one: which knob of [`PadLive`] is its.
    pub right_stick: bool,
}

/// How a foldable is held, beside which way up: the apps say, from the
/// system's fold. A device that does not fold, or shows its cover screen,
/// is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum PadFold {
    #[default]
    None,
    /// Opened flat.
    Flat,
    /// Stood up like a laptop, the pad on the half that lies down.
    Deck,
}

/// The layout while it is edited: what to draw.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PadEdit {
    pub controls: Vec<PadControl>,
    /// The control picked, by id: the one a pinch or the size buttons size.
    pub selected: Option<u8>,
    /// A finger holds a control: what floats over the pad keeps out of
    /// its way.
    pub moving: bool,
    /// A control was picked by this call: a light tap of haptics.
    pub picked: bool,
    /// This layout is not the one the pad comes with, so there is
    /// something to reset.
    pub changed: bool,
    /// The picked control can be made smaller, and larger.
    pub can_shrink: bool,
    pub can_grow: bool,
}

/// Where a person put one control: its center as a share of the room
/// inside the system's insets, and its size as a multiple of the size it
/// comes with. Shares, so a layout holds when the room changes a little
/// (an iPad's window resized, a system bar that comes and goes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Place {
    x: f64,
    y: f64,
    size: f64,
}

/// The smallest and largest a control is sized, as a multiple of the size
/// it comes with.
const SIZE_RANGE: (f64, f64) = (0.6, 2.0);
/// One press of a size button.
const SIZE_STEP: f64 = 1.1;
/// Two fingers that come down this close together while the layout is
/// edited are one pinch, as if they had landed in the same frame.
const TOGETHER: Duration = Duration::from_millis(150);
/// The file the layouts are kept in, in the device's data folder.
const LAYOUTS_FILE: &str = "touch-controller.json";

/// Every layout a person made on this device: for each way it is held
/// (`pose`), the controls they moved, by name. A control never moved is
/// not listed, so it follows the layout the pad comes with, also when an
/// update changes that.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Layouts {
    version: u32,
    #[serde(default)]
    poses: BTreeMap<String, BTreeMap<String, Place>>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Layouts {
    fn load(path: PathBuf) -> Self {
        let mut layouts = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            // A file from a version this one cannot read is left as it is
            // until the person changes a layout.
            .filter(|l| l.version == 1)
            .unwrap_or_default();
        for places in layouts.poses.values_mut() {
            places.retain(|_, p| p.x.is_finite() && p.y.is_finite() && p.size.is_finite());
        }
        layouts.path = Some(path);
        layouts
    }

    /// Written beside and renamed, so a layout is never half written.
    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        self.version = 1;
        self.poses.retain(|_, places| !places.is_empty());
        let Ok(bytes) = serde_json::to_vec_pretty(self) else {
            return;
        };
        let beside = path.with_extension("json.new");
        if std::fs::write(&beside, bytes).is_ok() {
            let _ = std::fs::rename(&beside, path);
        }
    }
}

/// The name a way of holding the device is kept under.
fn pose(size: (f64, f64), fold: PadFold) -> &'static str {
    let sideways = size.0 > size.1;
    match (fold, sideways) {
        (PadFold::Deck, _) => "deck",
        (PadFold::Flat, false) => "open-portrait",
        (PadFold::Flat, true) => "open-landscape",
        (PadFold::None, false) => "portrait",
        (PadFold::None, true) => "landscape",
    }
}

/// What the pad shows at this moment.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PadLive {
    /// The controls held down, by id.
    pub pressed: Vec<u8>,
    /// Where each stick's knob is, -1 to 1 from its center, positive
    /// right and down.
    pub left_x: f64,
    /// The left stick's knob, up and down.
    pub left_y: f64,
    /// The right stick's knob, sideways.
    pub right_x: f64,
    /// The right stick's knob, up and down.
    pub right_y: f64,
    /// The D-pad's directions held, as `pace_protocol`'s button bits.
    pub dpad: u32,
    /// A control was pressed by this call: a light tap of haptics.
    pub tapped: bool,
}

/// What a control sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sends {
    Button(u32),
    LeftTrigger,
    RightTrigger,
    DPad,
    LeftStick,
    RightStick,
}

struct Placed {
    control: PadControl,
    sends: Sends,
    /// What its place is kept under: the same in every version.
    name: &'static str,
    /// The size it comes with.
    base: (f64, f64),
}

/// Extra room around each control a finger still counts as on it.
const REACH: f64 = 6.0;
/// How far a stick's knob travels: this share of the stick's radius.
const KNOB_TRAVEL: f64 = 0.62;
/// Room left at the bottom in the middle for the Session Bar's pill: its
/// 52 (a 44 control and 4 around it) and the 8 under it.
const PILL_ROOM: f64 = 60.0;
/// The pill keeps this far from the screen's edge, as the apps put it.
const PILL_EDGE: f64 = 8.0;
/// And this far from any control.
const PILL_CLEAR: f64 = 4.0;
/// Within this share of the D-pad's half-width from its center, no
/// direction.
const DPAD_REST: f64 = 0.18;

impl Placed {
    fn contains(&self, x: f64, y: f64) -> bool {
        let c = &self.control;
        match c.kind {
            PadControlKind::Button | PadControlKind::Stick => {
                let (cx, cy) = (c.x + c.width / 2.0, c.y + c.height / 2.0);
                let r = c.width.max(c.height) / 2.0 + REACH;
                (x - cx).powi(2) + (y - cy).powi(2) <= r * r
            }
            _ => {
                x >= c.x - REACH
                    && x <= c.x + c.width + REACH
                    && y >= c.y - REACH
                    && y <= c.y + c.height + REACH
            }
        }
    }

    fn center(&self) -> (f64, f64) {
        let c = &self.control;
        (c.x + c.width / 2.0, c.y + c.height / 2.0)
    }
}

/// The D-pad's directions for a finger at (dx, dy) from its center, as
/// fractions of its half-width. Diagonals press two.
fn dpad_directions(dx: f64, dy: f64) -> u32 {
    if dx.hypot(dy) < DPAD_REST {
        return 0;
    }
    let angle = dy.atan2(dx).to_degrees();
    let near = |to: f64| {
        let d = (angle - to + 540.0).rem_euclid(360.0) - 180.0;
        d.abs() <= 67.5
    };
    let mut bits = 0;
    if near(0.0) {
        bits |= b::DPAD_RIGHT;
    }
    if near(90.0) {
        bits |= b::DPAD_DOWN;
    }
    if near(180.0) {
        bits |= b::DPAD_LEFT;
    }
    if near(-90.0) {
        bits |= b::DPAD_UP;
    }
    bits
}

fn axis(v: f64) -> i16 {
    let scaled = if v < 0.0 { v * 32768.0 } else { v * 32767.0 };
    scaled.round().clamp(-32768.0, 32767.0) as i16
}

/// The controls for a view of `width` by `height` points, kept inside the
/// insets (left, top, right, bottom), which are the system's: the notch and
/// the home indicator.
fn layout(width: f64, height: f64, insets: [f64; 4]) -> Vec<Placed> {
    let [il, it, ir, ib] = insets;
    let (left, top) = (il, it);
    let (w, h) = ((width - il - ir).max(120.0), (height - it - ib).max(120.0));
    let u = (w.min(h) / 8.0).clamp(30.0, 60.0);
    let m = u * 0.35;
    let (right, bottom) = (left + w, top + h);
    let mut out = Vec::with_capacity(21);
    let mut put = |kind, label: &'static str, sends, x: f64, y: f64, cw: f64, ch: f64| {
        let id = out.len() as u8;
        let name = match sends {
            Sends::LeftStick => "LeftStick",
            Sends::RightStick => "RightStick",
            Sends::DPad => "DPad",
            Sends::Button(b::GUIDE) => "Guide",
            _ => label,
        };
        out.push(Placed {
            control: PadControl {
                id,
                kind,
                label: label.to_owned(),
                x,
                y,
                width: cw,
                height: ch,
                right_stick: sends == Sends::RightStick,
            },
            sends,
            name,
            base: (cw, ch),
        });
    };
    let pill_w = (u * 1.9).min((w / 2.0 - m - u * 0.3) / 2.0);
    let pill_h = u * 0.85;
    let (stick, dpad, column) = (u * 3.0, u * 2.6, u * 3.0);
    let (lx, rx) = (left + m, right - m - column);
    let stick_y = bottom - m - stick;
    let (small, gap) = (u * 0.8, u * 0.15);
    let (face, mid) = (u * 0.98, left + w / 2.0);
    let spread = face * 1.02;
    // Held sideways the sticks leave room between them for the middle
    // row; held upright they do not, and everything stands in one block
    // above the sticks, the shoulders on top, where the thumbs reach them
    // and the picture keeps the top of the screen.
    let sideways = rx - (lx + column) >= (pill_w * 1.6 + gap * 2.0).max(small * 3.0 + gap * 2.0);
    let under_shoulders = if sideways {
        top + m + pill_h + u * 0.15
    } else {
        top + m
    };
    let dpad_y = (stick_y - u * 0.25 - dpad).max(under_shoulders);
    let fy = (stick_y - u * 0.25 - face * 1.5).max(under_shoulders + face * 1.5);
    // Clear of the Session Bar's pill, at the bottom edge in the middle.
    let row = if sideways {
        bottom - m - small - PILL_ROOM
    } else {
        dpad_y.min(fy - spread - face / 2.0) - small - gap
    };
    let upper = row - small - gap;
    let shoulder_y = if sideways {
        top + m
    } else {
        (upper - gap * 2.0 - pill_h).max(top + m)
    };
    // The shoulders and triggers: in the top corners held sideways, above
    // the block held upright.
    put(
        PadControlKind::Pill,
        "LT",
        Sends::LeftTrigger,
        left + m,
        shoulder_y,
        pill_w,
        pill_h,
    );
    put(
        PadControlKind::Pill,
        "LB",
        Sends::Button(b::LEFT_SHOULDER),
        left + m + pill_w + u * 0.2,
        shoulder_y,
        pill_w,
        pill_h,
    );
    put(
        PadControlKind::Pill,
        "RT",
        Sends::RightTrigger,
        right - m - pill_w,
        shoulder_y,
        pill_w,
        pill_h,
    );
    put(
        PadControlKind::Pill,
        "RB",
        Sends::Button(b::RIGHT_SHOULDER),
        right - m - pill_w * 2.0 - u * 0.2,
        shoulder_y,
        pill_w,
        pill_h,
    );
    // The left side: the D-pad above the stick.
    put(
        PadControlKind::Stick,
        "",
        Sends::LeftStick,
        lx,
        stick_y,
        stick,
        stick,
    );
    put(
        PadControlKind::DPad,
        "",
        Sends::DPad,
        lx + (column - dpad) / 2.0,
        dpad_y,
        dpad,
        dpad,
    );
    // The right side: the face buttons above the stick.
    put(
        PadControlKind::Stick,
        "",
        Sends::RightStick,
        rx,
        stick_y,
        stick,
        stick,
    );
    let fx = rx + column / 2.0;
    for (label, bit, dx, dy) in [
        ("A", b::SOUTH, 0.0, spread),
        ("B", b::EAST, spread, 0.0),
        ("X", b::WEST, -spread, 0.0),
        ("Y", b::NORTH, 0.0, -spread),
    ] {
        put(
            PadControlKind::Button,
            label,
            Sends::Button(bit),
            fx + dx - face / 2.0,
            fy + dy - face / 2.0,
            face,
            face,
        );
    }
    // The middle: the stick clicks and Guide above Back and Start.
    put(
        PadControlKind::Pill,
        "Back",
        Sends::Button(b::BACK),
        mid - gap - pill_w * 0.8,
        row,
        pill_w * 0.8,
        small,
    );
    put(
        PadControlKind::Pill,
        "Start",
        Sends::Button(b::START),
        mid + gap,
        row,
        pill_w * 0.8,
        small,
    );
    put(
        PadControlKind::Button,
        "L3",
        Sends::Button(b::LEFT_STICK),
        mid - small * 1.5 - gap,
        upper,
        small,
        small,
    );
    put(
        PadControlKind::Button,
        "\u{2302}",
        Sends::Button(b::GUIDE),
        mid - small / 2.0,
        upper,
        small,
        small,
    );
    put(
        PadControlKind::Button,
        "R3",
        Sends::Button(b::RIGHT_STICK),
        mid + small / 2.0 + gap,
        upper,
        small,
        small,
    );
    out
}

/// Where the Session Bar's folded pill goes while the pad is up, in the
/// view's points: its top left corner.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct PillSpot {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
}

/// A place for a pill of `pw` by `ph` clear of every control: its home at
/// the bottom center when the controls leave it (a phone held sideways,
/// where the middle row stands above it), else at the top center, beside
/// the shoulders or under them. `None` when nothing is clear.
fn pill_spot(
    controls: &[Placed],
    (width, height): (f64, f64),
    insets: [f64; 4],
    (pw, ph): (f64, f64),
) -> Option<PillSpot> {
    let [il, it, ir, _] = insets;
    let x = il + (width - il - ir - pw) / 2.0;
    let clear = |y: f64| {
        controls.iter().all(|c| {
            let c = &c.control;
            let pad = REACH + PILL_CLEAR;
            x + pw <= c.x - pad
                || x >= c.x + c.width + pad
                || y + ph <= c.y - pad
                || y >= c.y + c.height + pad
        })
    };
    // The shoulders' row: the top controls' bottom edge.
    let shoulders = controls
        .iter()
        .filter(|c| c.control.kind == PadControlKind::Pill && c.control.y < height / 3.0)
        .map(|c| c.control.y + c.control.height)
        .fold(it, f64::max);
    [
        height - PILL_EDGE - ph,
        it + PILL_EDGE,
        shoulders + REACH + PILL_CLEAR + PILL_EDGE,
    ]
    .into_iter()
    .find(|&y| y >= 0.0 && y + ph <= height && clear(y))
    .map(|y| PillSpot { x, y })
}

/// The room the picture is fitted in while the pad is up, in the view's
/// points.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct PadRoom {
    /// Its left edge.
    pub x: f64,
    /// Its top edge.
    pub y: f64,
    /// Its width.
    pub width: f64,
    /// Its height.
    pub height: f64,
}

/// The pill's size as the apps draw it (a 44 control and 4 around it),
/// for finding where it goes before it is measured.
const PILL_GUESS: (f64, f64) = (160.0, 52.0);

/// The picture's scale fitted in `w` by `h`.
fn scale(w: f64, h: f64, (pw, ph): (f64, f64)) -> f64 {
    (w / pw).min(h / ph).max(0.0)
}

/// Where a picture of `pw` by `ph` goes while the pad is up: between the
/// top row (the shoulders, and the pill when it goes under them) and the
/// lower controls, when it is as large there as over the whole view (a
/// phone held upright, where a picture is narrower than its room), so no
/// control covers it; right under the top row at its whole size where it
/// is as wide as the view but that room is too short (a foldable opened
/// flat). `None` where the picture is as tall as the view (held
/// sideways): it takes the whole view then, and the controls stand over
/// its sides.
fn picture_room(
    controls: &[Placed],
    (width, height): (f64, f64),
    insets: [f64; 4],
    picture: (f64, f64),
) -> Option<PadRoom> {
    let [il, it, ir, ib] = insets;
    if picture.0 <= 0.0 || picture.1 <= 0.0 {
        return None;
    }
    let (w, h) = (width - il - ir, height - it - ib);
    let whole = scale(w, h, picture);
    let upper = |c: &&Placed| c.control.y < height / 3.0;
    let mut top = controls
        .iter()
        .filter(upper)
        .map(|c| c.control.y + c.control.height)
        .fold(it, f64::max);
    // The pill, when it sits under the shoulders, keeps its row.
    if let Some(spot) = pill_spot(controls, (width, height), insets, PILL_GUESS)
        && spot.y < height / 3.0
    {
        top = top.max(spot.y + PILL_GUESS.1);
    }
    let bottom = controls
        .iter()
        .filter(|c| !upper(c))
        .map(|c| c.control.y)
        .fold(height - ib, f64::min);
    let (top, bottom) = (top + PILL_EDGE, bottom - PILL_EDGE);
    if bottom > top && scale(w, bottom - top, picture) >= whole * 0.98 {
        return Some(PadRoom {
            x: il,
            y: top,
            width: w,
            height: bottom - top,
        });
    }
    // No such room, and the picture is as wide as the view (a foldable
    // opened flat, a tablet held upright): it stands right under the top
    // row at its whole size, where the lower controls cover the least of
    // it, never zoomed to fill the height as a desktop is.
    let tall = picture.1 * whole;
    (w / picture.0 <= h / picture.1 && top + tall <= height - ib).then_some(PadRoom {
        x: il,
        y: top,
        width: w,
        height: tall,
    })
}

/// What one finger is on.
#[derive(Clone, Copy)]
struct Finger {
    id: u64,
    /// The control, by index.
    on: usize,
    /// Where it came down: a stick is measured from there, so it starts
    /// centered wherever the thumb lands.
    origin: (f64, f64),
    at: (f64, f64),
}

#[derive(Default)]
struct Inner {
    controls: Vec<Placed>,
    size: (f64, f64),
    insets: [f64; 4],
    fingers: Vec<Finger>,
    /// The slot this pad holds on the host, while it is shown.
    slot: Option<u8>,
    last: ControllerState,
    fold: PadFold,
    layouts: Layouts,
    /// The layout is being edited.
    edit: Option<Edit>,
}

/// An edit of the layout in progress.
#[derive(Default)]
struct Edit {
    /// The control picked, by index.
    selected: Option<usize>,
    /// Every finger down, and where.
    fingers: Vec<(u64, (f64, f64))>,
    /// The finger moving the picked control, and how far from the
    /// control's center it took hold.
    drag: Option<(u64, (f64, f64))>,
    /// Two fingers sizing the picked control: how far apart they began,
    /// and the control's size then.
    pinch: Option<(f64, f64)>,
    /// When the first finger of those down now came down.
    first_down: Option<Instant>,
}

impl Inner {
    /// The room the controls are laid out in: left, top, width, height.
    fn room(&self) -> (f64, f64, f64, f64) {
        let [il, it, ir, ib] = self.insets;
        (
            il,
            it,
            (self.size.0 - il - ir).max(120.0),
            (self.size.1 - it - ib).max(120.0),
        )
    }

    /// Lays the controls out as the pad comes, then puts each one the
    /// person moved, in this way of holding the device, where they put it.
    fn arrange(&mut self) {
        self.controls = layout(self.size.0, self.size.1, self.insets);
        let Some(places) = self.layouts.poses.get(pose(self.size, self.fold)) else {
            return;
        };
        let places: Vec<(usize, Place)> = self
            .controls
            .iter()
            .enumerate()
            .filter_map(|(i, c)| Some((i, *places.get(c.name)?)))
            .collect();
        let (left, top, w, h) = self.room();
        for (i, place) in places {
            self.set(i, (left + place.x * w, top + place.y * h), place.size);
        }
    }

    /// Puts control `i`'s center at `center`, at `size` times the size it
    /// comes with, kept whole inside the room. Returns where it went.
    fn set(&mut self, i: usize, center: (f64, f64), size: f64) -> Place {
        let (left, top, w, h) = self.room();
        let placed = &mut self.controls[i];
        let fits = (w / placed.base.0).min(h / placed.base.1);
        let size = size.clamp(SIZE_RANGE.0, SIZE_RANGE.1.min(fits).max(SIZE_RANGE.0));
        let (cw, ch) = (placed.base.0 * size, placed.base.1 * size);
        let cx = center
            .0
            .clamp(left + cw / 2.0, (left + w - cw / 2.0).max(left + cw / 2.0));
        let cy = center
            .1
            .clamp(top + ch / 2.0, (top + h - ch / 2.0).max(top + ch / 2.0));
        let c = &mut placed.control;
        (c.x, c.y, c.width, c.height) = (cx - cw / 2.0, cy - ch / 2.0, cw, ch);
        Place {
            x: (cx - left) / w,
            y: (cy - top) / h,
            size,
        }
    }

    /// Moves or sizes control `i` as the person asked, and remembers it
    /// for this way of holding the device.
    fn put(&mut self, i: usize, center: (f64, f64), size: f64) {
        let place = self.set(i, center, size);
        let name = self.controls[i].name;
        self.layouts
            .poses
            .entry(pose(self.size, self.fold).to_owned())
            .or_default()
            .insert(name.to_owned(), place);
    }

    /// Control `i`'s size, as a multiple of the size it comes with.
    fn size_of(&self, i: usize) -> f64 {
        self.controls[i].control.width / self.controls[i].base.0
    }

    /// What to draw of the layout being edited.
    fn editing(&self, picked: bool) -> PadEdit {
        let edit = self.edit.as_ref();
        let selected = edit
            .and_then(|e| e.selected)
            .filter(|&i| i < self.controls.len());
        let size = selected.map(|i| self.size_of(i));
        PadEdit {
            controls: self.controls.iter().map(|c| c.control.clone()).collect(),
            selected: selected.map(|i| self.controls[i].control.id),
            moving: edit.is_some_and(|e| e.drag.is_some() || e.pinch.is_some()),
            picked,
            changed: self
                .layouts
                .poses
                .get(pose(self.size, self.fold))
                .is_some_and(|places| !places.is_empty()),
            // A hair inside the range, so a size at its end reads as there.
            can_shrink: size.is_some_and(|s| s > SIZE_RANGE.0 + 0.005),
            can_grow: size.is_some_and(|s| s < SIZE_RANGE.1 - 0.005),
        }
    }

    /// Fingers changed while the layout is edited: see
    /// [`TouchGamepad::edit_touches`]. True when a control was picked.
    fn edit_touches(&mut self, touches: Vec<RawTouch>) -> bool {
        let Some(mut edit) = self.edit.take() else {
            return false;
        };
        let mut picked = false;
        for touch in touches {
            let at = (touch.x, touch.y);
            let index = edit.fingers.iter().position(|f| f.0 == touch.id);
            match touch.phase {
                TouchPhase::Down => {
                    match index {
                        Some(i) => edit.fingers[i].1 = at,
                        None => edit.fingers.push((touch.id, at)),
                    }
                    if edit.fingers.len() == 1 {
                        edit.first_down = Some(Instant::now());
                        if let Some(on) = self.at(at.0, at.1) {
                            let center = self.controls[on].center();
                            picked = edit.selected != Some(on);
                            edit.selected = Some(on);
                            edit.drag = Some((touch.id, (at.0 - center.0, at.1 - center.1)));
                        }
                    } else if edit.fingers.len() == 2 {
                        let (a, b) = (edit.fingers[0].1, edit.fingers[1].1);
                        // A finger that was already holding a control sizes
                        // it with the second. Two that land together, as a
                        // touchscreen often reports them, size the control
                        // between them: the first of them to be reported
                        // may be on a neighbor, or on nothing.
                        let together = edit.first_down.is_some_and(|t| t.elapsed() < TOGETHER);
                        let on = if edit.drag.is_some() && !together {
                            edit.selected
                        } else {
                            let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                            self.at(mid.0, mid.1)
                                .or_else(|| self.at(a.0, a.1))
                                .or_else(|| self.at(b.0, b.1))
                                .or(edit.selected)
                        };
                        if let Some(on) = on {
                            picked |= edit.selected != Some(on);
                            edit.selected = Some(on);
                            // The move ends where it is; the two fingers size.
                            edit.drag = None;
                            edit.pinch =
                                Some(((a.0 - b.0).hypot(a.1 - b.1).max(1.0), self.size_of(on)));
                        }
                    }
                }
                TouchPhase::Moved => {
                    let Some(i) = index else { continue };
                    edit.fingers[i].1 = at;
                    let Some(on) = edit.selected else { continue };
                    if let Some((apart, size)) = edit.pinch
                        && edit.fingers.len() == 2
                    {
                        let (a, b) = (edit.fingers[0].1, edit.fingers[1].1);
                        let now = (a.0 - b.0).hypot(a.1 - b.1);
                        let center = self.controls[on].center();
                        self.put(on, center, size * now / apart);
                    } else if let Some((finger, offset)) = edit.drag
                        && finger == touch.id
                    {
                        let size = self.size_of(on);
                        self.put(on, (at.0 - offset.0, at.1 - offset.1), size);
                    }
                }
                TouchPhase::Up | TouchPhase::Canceled => {
                    if let Some(i) = index {
                        edit.fingers.swap_remove(i);
                    }
                    // A finger left of two does not take the control up
                    // again: it would jump to it.
                    edit.pinch = None;
                    edit.drag = None;
                    if edit.fingers.is_empty() {
                        self.layouts.save();
                    }
                }
            }
        }
        self.edit = Some(edit);
        picked
    }

    fn at(&self, x: f64, y: f64) -> Option<usize> {
        // The last placed is on top: the small buttons before the sticks
        // they may overlap on a narrow screen.
        self.controls.iter().rposition(|c| c.contains(x, y))
    }

    /// What the fingers add up to, for the host and for the drawing.
    fn read(&self) -> (ControllerState, PadLive) {
        let mut state = ControllerState::default();
        let mut live = PadLive {
            pressed: Vec::with_capacity(self.fingers.len()),
            left_x: 0.0,
            left_y: 0.0,
            right_x: 0.0,
            right_y: 0.0,
            dpad: 0,
            tapped: false,
        };
        for finger in &self.fingers {
            let Some(placed) = self.controls.get(finger.on) else {
                continue;
            };
            if !live.pressed.contains(&placed.control.id) {
                live.pressed.push(placed.control.id);
            }
            match placed.sends {
                Sends::Button(bit) => state.buttons |= bit,
                Sends::LeftTrigger => state.left_trigger = u16::MAX,
                Sends::RightTrigger => state.right_trigger = u16::MAX,
                Sends::DPad => {
                    let (cx, cy) = placed.center();
                    let half = placed.control.width / 2.0;
                    let bits =
                        dpad_directions((finger.at.0 - cx) / half, (finger.at.1 - cy) / half);
                    state.buttons |= bits;
                    live.dpad |= bits;
                }
                Sends::LeftStick | Sends::RightStick => {
                    let reach = placed.control.width / 2.0 * KNOB_TRAVEL;
                    let (mut dx, mut dy) = (
                        (finger.at.0 - finger.origin.0) / reach,
                        (finger.at.1 - finger.origin.1) / reach,
                    );
                    let length = dx.hypot(dy);
                    if length > 1.0 {
                        dx /= length;
                        dy /= length;
                    }
                    if placed.sends == Sends::LeftStick {
                        state.left_x = axis(dx);
                        state.left_y = axis(dy);
                        live.left_x = dx;
                        live.left_y = dy;
                    } else {
                        state.right_x = axis(dx);
                        state.right_y = axis(dy);
                        live.right_x = dx;
                        live.right_y = dy;
                    }
                }
            }
        }
        (state, live)
    }
}

/// A session's touch gamepad.
#[derive(uniffi::Object)]
pub struct TouchGamepad {
    session: Arc<Session>,
    inner: Mutex<Inner>,
}

#[uniffi::export]
impl TouchGamepad {
    /// An on-screen controller for `session`, not yet shown.
    #[uniffi::constructor]
    pub fn new(session: Arc<Session>) -> Arc<Self> {
        Arc::new(Self {
            session,
            inner: Mutex::default(),
        })
    }

    /// Puts the pad on the host as a controller. False when every slot the
    /// host takes is full, or it takes none.
    pub fn show(&self) -> bool {
        let mut s = self.inner.locked();
        if s.slot.is_none() {
            s.slot = self.session.shared.gamepads.touch_on();
        }
        s.slot.is_some()
    }

    /// Takes the pad off the host, letting go of whatever it held.
    pub fn hide(&self) {
        let mut s = self.inner.locked();
        s.fingers.clear();
        s.edit = None;
        s.last = ControllerState::default();
        if s.slot.take().is_some() {
            self.session.shared.gamepads.touch_off();
        }
    }

    /// Keeps the layouts a person makes in `data_dir`, the device's data
    /// folder, and reads the ones made before: they outlive the session,
    /// the app's restarts and its updates. Until this is called a layout
    /// lasts as long as the pad.
    pub fn keep_layouts_in(&self, data_dir: String) {
        let mut s = self.inner.locked();
        s.layouts = Layouts::load(PathBuf::from(data_dir).join(LAYOUTS_FILE));
        if !s.controls.is_empty() {
            s.arrange();
        }
    }

    /// The view's size and the system's insets (left, top, right, bottom),
    /// in points, and how a foldable is held. Returns the controls to
    /// draw: where the person put them for this way of holding the device,
    /// or as the pad comes.
    #[allow(clippy::too_many_arguments)]
    pub fn set_surface(
        &self,
        width: f64,
        height: f64,
        inset_left: f64,
        inset_top: f64,
        inset_right: f64,
        inset_bottom: f64,
        fold: PadFold,
    ) -> Vec<PadControl> {
        let mut s = self.inner.locked();
        let insets = [inset_left, inset_top, inset_right, inset_bottom];
        if s.size != (width, height)
            || s.insets != insets
            || s.fold != fold
            || s.controls.is_empty()
        {
            s.size = (width, height);
            s.insets = insets;
            s.fold = fold;
            s.arrange();
            // Fingers on the old layout let go: a turned phone is a new
            // grip. An edit goes on, in the layout for the new grip.
            if let Some(edit) = &mut s.edit {
                *edit = Edit::default();
            }
            s.fingers.clear();
            let (state, _) = s.read();
            if s.slot.is_some() && state != s.last {
                s.last = state;
                self.session.shared.gamepads.touch_state(state);
            }
        }
        s.controls.iter().map(|c| c.control.clone()).collect()
    }

    /// Where the Session Bar's folded pill, `width` by `height` points, sits
    /// clear of the controls while the pad is up (in the view's points, as
    /// [`Self::set_surface`] laid it out). `None` before the first layout,
    /// or when no place is clear.
    pub fn pill_spot(&self, width: f64, height: f64) -> Option<PillSpot> {
        let s = self.inner.locked();
        if s.controls.is_empty() {
            return None;
        }
        pill_spot(&s.controls, s.size, s.insets, (width, height))
    }

    /// The room a picture of `width` by `height` pixels is fitted in while
    /// the pad is up, in the view's points: between the controls where it
    /// loses nothing there, else `None`, the whole view.
    pub fn picture_room(&self, width: f64, height: f64) -> Option<PadRoom> {
        let s = self.inner.locked();
        if s.controls.is_empty() {
            return None;
        }
        picture_room(&s.controls, s.size, s.insets, (width, height))
    }

    /// Whether a touch at this point is the pad's. Anywhere else it belongs
    /// to the picture beneath. While the layout is edited every touch is
    /// the pad's, so none reaches the computer.
    pub fn hit(&self, x: f64, y: f64) -> bool {
        let s = self.inner.locked();
        s.edit.is_some() || s.at(x, y).is_some()
    }

    /// Starts editing the layout: the pad lets go of everything it held
    /// and sends the host nothing until [`Self::end_edit`].
    pub fn begin_edit(&self) -> PadEdit {
        let mut s = self.inner.locked();
        s.fingers.clear();
        s.edit = Some(Edit::default());
        self.send(&mut s);
        s.editing(false)
    }

    /// Whether the layout is being edited.
    pub fn editing(&self) -> bool {
        self.inner.locked().edit.is_some()
    }

    /// Fingers changed while the layout is edited. One finger on a control
    /// picks it and moves it; a second finger down sizes it as the two
    /// spread or close. Two fingers that come down together (in one frame,
    /// or nearly) pick and size the control between them, or the one
    /// either is on, else the one picked before.
    pub fn edit_touches(&self, touches: Vec<RawTouch>) -> PadEdit {
        let mut s = self.inner.locked();
        let picked = s.edit_touches(touches);
        s.editing(picked)
    }

    /// Makes the picked control one step larger or smaller.
    pub fn edit_size(&self, larger: bool) -> PadEdit {
        let mut s = self.inner.locked();
        if let Some(on) = s.edit.as_ref().and_then(|e| e.selected)
            && on < s.controls.len()
        {
            let size = s.size_of(on);
            let center = s.controls[on].center();
            s.put(
                on,
                center,
                if larger {
                    size * SIZE_STEP
                } else {
                    size / SIZE_STEP
                },
            );
            s.layouts.save();
        }
        s.editing(false)
    }

    /// Puts every control back where the pad comes with it, for this way
    /// of holding the device. The layouts for the other ways are kept.
    pub fn reset_layout(&self) -> PadEdit {
        let mut s = self.inner.locked();
        let pose = pose(s.size, s.fold);
        s.layouts.poses.remove(pose);
        s.layouts.save();
        s.arrange();
        if let Some(edit) = &mut s.edit {
            *edit = Edit::default();
        }
        s.editing(false)
    }

    /// Done editing: the pad plays again, with the layout as it is now.
    /// Returns the controls to draw.
    pub fn end_edit(&self) -> Vec<PadControl> {
        let mut s = self.inner.locked();
        if s.edit.take().is_some() {
            s.layouts.save();
        }
        s.controls.iter().map(|c| c.control.clone()).collect()
    }

    /// Fingers on the pad changed. Returns what to draw.
    pub fn touches(&self, touches: Vec<RawTouch>) -> PadLive {
        let mut s = self.inner.locked();
        // While the layout is edited no finger plays.
        if s.edit.is_some() {
            return s.read().1;
        }
        let mut tapped = false;
        for touch in touches {
            let index = s.fingers.iter().position(|f| f.id == touch.id);
            match touch.phase {
                TouchPhase::Down => {
                    if let Some(on) = s.at(touch.x, touch.y) {
                        let finger = Finger {
                            id: touch.id,
                            on,
                            origin: (touch.x, touch.y),
                            at: (touch.x, touch.y),
                        };
                        match index {
                            Some(i) => s.fingers[i] = finger,
                            None => s.fingers.push(finger),
                        }
                        tapped = true;
                    }
                }
                TouchPhase::Moved => {
                    let Some(i) = index else { continue };
                    s.fingers[i].at = (touch.x, touch.y);
                    // A thumb rolls across the buttons: it presses
                    // whichever it reaches. A stick or the D-pad keeps its
                    // finger wherever it goes.
                    let held = s.fingers[i].on;
                    let sliding = matches!(
                        s.controls.get(held).map(|c| c.control.kind),
                        Some(PadControlKind::Button)
                    );
                    if sliding
                        && !s.controls[held].contains(touch.x, touch.y)
                        && let Some(next) = s.at(touch.x, touch.y)
                        && s.controls[next].control.kind == PadControlKind::Button
                    {
                        s.fingers[i].on = next;
                        tapped = true;
                    }
                }
                TouchPhase::Up | TouchPhase::Canceled => {
                    if let Some(i) = index {
                        s.fingers.swap_remove(i);
                    }
                }
            }
        }
        let (state, mut live) = s.read();
        live.tapped = tapped;
        if s.slot.is_some() && state != s.last {
            s.last = state;
            self.session.shared.gamepads.touch_state(state);
        }
        live
    }

    /// Lets go of everything: the view went away or lost its touches.
    pub fn release_all(&self) -> PadLive {
        let mut s = self.inner.locked();
        s.fingers.clear();
        let (state, live) = s.read();
        if s.slot.is_some() && state != s.last {
            s.last = state;
            self.session.shared.gamepads.touch_state(state);
        }
        live
    }
}

impl TouchGamepad {
    /// Tells the host what the fingers add up to, when that changed.
    fn send(&self, s: &mut Inner) {
        let (state, _) = s.read();
        if s.slot.is_some() && state != s.last {
            s.last = state;
            self.session.shared.gamepads.touch_state(state);
        }
    }
}

impl Drop for TouchGamepad {
    fn drop(&mut self) {
        self.hide();
    }
}
