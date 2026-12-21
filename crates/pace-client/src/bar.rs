//! Which buttons a phone's or a tablet's Session Bar shows, and in what
//! order: decided here once, so the iPhone, the iPad and Android show the
//! same row, and each app only draws the buttons it is given. What each
//! button does stays the app's.
//!
//! The order is what the person reaches for first in each pose. Held in
//! the hand, the bar leads with the keyboard and how a finger points. Stood
//! up like a laptop, the deck below the crease is the keyboard and the
//! trackpad, so neither is offered, and the bar leads with what the deck
//! cannot do: the monitors, the sound, the picture, who else is there and
//! how the link is doing. At the largest text sizes only the first few fit
//! before the row scrolls, which is why the order matters.
//!
//! The desktop's bar is the kit's (`brand/README.md`, "Session Bar"): a
//! window has room for every slot and a More menu, and no pose.
//!
//! No I/O and nothing of one platform.

/// A button of the Session Bar on a phone or a tablet. Disconnect is not
/// one: it is always last and apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BarTool {
    /// The screen alone on the whole display, or back to the tabs.
    FullScreen,
    /// Raises or lowers the on-screen keyboard.
    Keyboard,
    /// A finger steers a pointer, or touches where it lands.
    Trackpad,
    /// The touch controller, while no real controller is connected.
    TouchController,
    /// Locks a connected mouse to the picture.
    Mouse,
    /// Sends files and photos to the computer.
    Send,
    /// What a guest may do here, in place of Send.
    Seat,
    /// The computer's terminal and files.
    Terminal,
    /// Mute and unmute.
    Sound,
    /// The Monitors menu.
    Monitors,
    /// The picture on a display plugged into this device, or back here.
    Display,
    /// Who else is here, and Guests…
    Here,
    /// What the picture favors.
    Picture,
    /// The game controllers connected here, with their count.
    Controllers,
    /// The statistics line.
    Statistics,
}

/// What a Session Bar is drawn for now.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct BarShape {
    /// Stood up like a laptop: the deck below the crease is the keyboard
    /// and the trackpad.
    pub deck: bool,
    /// The screen can go full screen here (a tablet with room for tabs).
    pub can_full_screen: bool,
    /// This device types and points on the computer (a guest that may
    /// only watch does neither).
    pub types: bool,
    /// This device is a guest of the computer.
    pub guest: bool,
    /// The session is connected.
    pub live: bool,
    /// Real game controllers connected here.
    pub controllers: u32,
    /// A mouse is connected that can be locked to the picture.
    pub mouse: bool,
    /// The computer's terminal and files can be offered from here.
    pub shell: bool,
    /// The computer has a Monitors menu (more than one monitor, or a
    /// screen to add, blank or keep to one).
    pub monitors: bool,
    /// A display is plugged into this device.
    pub display: bool,
    /// Other devices have the computer open.
    pub others: bool,
    /// The computer sends this device its sound: a second screen is sent
    /// none, so it has nothing to mute.
    pub sound: bool,
}

/// The Session Bar's buttons for `shape`, in order: only those that do
/// something here.
#[uniffi::export]
pub fn session_bar(shape: BarShape) -> Vec<BarTool> {
    use BarTool::*;
    let order: &[BarTool] = if shape.deck {
        &[
            Monitors,
            Sound,
            Picture,
            Here,
            Statistics,
            Send,
            Seat,
            Terminal,
            FullScreen,
            TouchController,
            Controllers,
            Display,
            Mouse,
        ]
    } else {
        // Upright, a phone shows four before the row scrolls: what every
        // session starts with, then what makes it look and play better,
        // then the rest.
        &[
            FullScreen,
            Keyboard,
            Trackpad,
            Picture,
            Monitors,
            TouchController,
            Sound,
            Statistics,
            Mouse,
            Send,
            Seat,
            Terminal,
            Display,
            Here,
            Controllers,
        ]
    };
    order
        .iter()
        .copied()
        .filter(|tool| shows(*tool, &shape))
        .collect()
}

/// Where a phone's or a tablet's folded Session Bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PillPlace {
    /// The pill, over the picture where it rests: its home at the bottom
    /// center, or where it was dragged.
    Floating,
    /// A tab at the start of the key row over the keyboard: the lamp, and
    /// the picture's state (`crate::PictureState`) as its mark. Nothing of
    /// the bar floats over the picture while the person types. A tap puts
    /// the keyboard away and unfolds the bar, which then has the screen's
    /// room; Keyboard, first in its row, brings the keyboard back.
    KeyRow,
}

/// Where the folded Session Bar is: in the key row while the on-screen
/// keyboard (or a hardware keyboard's key row) is up, held upright or
/// sideways, on a phone or a tablet; the pill otherwise. Held sideways,
/// the keyboard and the typing preview leave a strip about as tall as the
/// pill (96 points on an iPhone, 48 dp on Android), and the pill floating
/// there covered the field being typed into; upright, it still took a
/// pill's height from what the keyboard leaves. In the key row it takes
/// none.
#[uniffi::export]
pub fn pill_place(keyboard_up: bool) -> PillPlace {
    if keyboard_up {
        PillPlace::KeyRow
    } else {
        PillPlace::Floating
    }
}

/// How a phone's or a tablet's row of Session Bar buttons sits in the room
/// the open panel gives it, beside Disconnect.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct BarRow {
    /// More buttons than fit: the row scrolls between two chevron lanes.
    pub scrolls: bool,
    /// How many buttons show at once: all of them, or as many as fit whole.
    pub shown: u32,
    /// The space between two buttons: the kit's, or while the row scrolls,
    /// wider, so the buttons shown fill the room between the lanes and none
    /// is ever cut at an edge.
    pub gap: f64,
    /// The width of what shows of the row: every button, or while it
    /// scrolls, the window between the lanes.
    pub width: f64,
    /// How many buttons one chevron moves the row: a window's worth, less
    /// the one at the edge, which stays in view so the eye keeps its place.
    pub page: u32,
}

/// How `count` buttons `button` wide, `gap` apart, sit in `room`, with a
/// lane `lane` wide at each side for a chevron while they scroll.
///
/// A scrolling row shows whole buttons only and comes to rest on one
/// (every resting place is a multiple of `button + gap`): a button cut in
/// half beside a chevron reads as a broken bar, not as more to come
/// (brand/README.md, "Session Bar").
#[uniffi::export]
pub fn bar_row(room: f64, button: f64, gap: f64, lane: f64, count: u32) -> BarRow {
    let whole = count as f64 * button + count.saturating_sub(1) as f64 * gap;
    if whole <= room || count <= 1 || button <= 0.0 {
        return BarRow {
            scrolls: false,
            shown: count,
            gap,
            width: whole,
            page: count,
        };
    }
    let window = (room - 2.0 * lane).max(button);
    let shown = (((window + gap) / (button + gap)).floor() as u32).clamp(1, count - 1);
    let gap = if shown > 1 {
        (window - shown as f64 * button) / (shown - 1) as f64
    } else {
        gap
    };
    BarRow {
        scrolls: true,
        shown,
        gap,
        width: shown as f64 * button + (shown - 1) as f64 * gap,
        page: shown.saturating_sub(1).max(1),
    }
}

/// Whether `tool` does something for `shape`.
fn shows(tool: BarTool, s: &BarShape) -> bool {
    match tool {
        BarTool::FullScreen => s.can_full_screen,
        // The deck is the keyboard and the trackpad.
        BarTool::Keyboard | BarTool::Trackpad => s.types && !s.deck,
        BarTool::TouchController => s.controllers == 0 && s.live,
        BarTool::Mouse => s.mouse,
        // A guest sends no files and opens no shell.
        BarTool::Send => !s.guest,
        BarTool::Seat => s.guest,
        BarTool::Terminal => s.shell && !s.guest,
        BarTool::Sound => s.sound,
        BarTool::Statistics => true,
        // A guest chooses nothing of what the picture shows.
        BarTool::Monitors => s.monitors && !s.guest,
        BarTool::Display => s.display,
        // A guest is shown who else is here, and its owner Guests….
        BarTool::Here => s.others || !s.guest,
        BarTool::Picture => s.live,
        BarTool::Controllers => s.controllers > 0,
    }
}
