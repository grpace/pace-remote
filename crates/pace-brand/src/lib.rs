//! The Pace Remote brand kit for the Rust programs: every color, size,
//! radius and timing in `brand/tokens.json`, the kit's fonts, and the mark.
//! `brand/README.md` says how each is used.
//!
//! The values come from `tokens.rs`, which `scripts/tokens.py` writes from
//! `brand/tokens.json` (the same script writes the phone apps' files), so
//! the programs need no JSON at run time and no value is typed twice.
//! Change the kit, then run the script.

/// Every token, as `brand/tokens.json` names it (generated).
pub mod tokens;

/// A color in sRGB, with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const fn hex(rgb: u32) -> Self {
        Self((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }

    /// The same color at `alpha` (0 to 1).
    pub const fn alpha(self, alpha: f32) -> Self {
        Self(self.0, self.1, self.2, (alpha * 255.0 + 0.5) as u8)
    }

    pub const fn rgba(self) -> [u8; 4] {
        [self.0, self.1, self.2, self.3]
    }
}

/// The neutral ramp, white to near black.
pub mod graphite {
    use super::Rgba;
    pub const G0: Rgba = Rgba::hex(crate::tokens::color::graphite::G0);
    pub const G25: Rgba = Rgba::hex(crate::tokens::color::graphite::G25);
    pub const G50: Rgba = Rgba::hex(crate::tokens::color::graphite::G50);
    pub const G75: Rgba = Rgba::hex(crate::tokens::color::graphite::G75);
    pub const G100: Rgba = Rgba::hex(crate::tokens::color::graphite::G100);
    pub const G150: Rgba = Rgba::hex(crate::tokens::color::graphite::G150);
    pub const G200: Rgba = Rgba::hex(crate::tokens::color::graphite::G200);
    pub const G225: Rgba = Rgba::hex(crate::tokens::color::graphite::G225);
    pub const G300: Rgba = Rgba::hex(crate::tokens::color::graphite::G300);
    pub const G400: Rgba = Rgba::hex(crate::tokens::color::graphite::G400);
    pub const G450: Rgba = Rgba::hex(crate::tokens::color::graphite::G450);
    pub const G550: Rgba = Rgba::hex(crate::tokens::color::graphite::G550);
    pub const G600: Rgba = Rgba::hex(crate::tokens::color::graphite::G600);
    pub const G700: Rgba = Rgba::hex(crate::tokens::color::graphite::G700);
    pub const G800: Rgba = Rgba::hex(crate::tokens::color::graphite::G800);
    pub const G825: Rgba = Rgba::hex(crate::tokens::color::graphite::G825);
    pub const G850: Rgba = Rgba::hex(crate::tokens::color::graphite::G850);
    pub const G900: Rgba = Rgba::hex(crate::tokens::color::graphite::G900);
    pub const G950: Rgba = Rgba::hex(crate::tokens::color::graphite::G950);
}

/// A QR code's squares and its panel: the same in both themes, so any
/// camera reads it.
pub mod qr {
    use super::Rgba;
    pub const INK: Rgba = Rgba::hex(crate::tokens::qr::INK);
    pub const PANEL: Rgba = Rgba::hex(crate::tokens::qr::PANEL);
}

/// A switch's thumb while off, in both themes.
pub mod switch {
    use super::Rgba;
    pub const THUMB: Rgba = Rgba::hex(crate::tokens::switch::THUMB);
}

/// The lamp's green.
pub mod signal {
    use super::Rgba;
    pub const S50: Rgba = Rgba::hex(crate::tokens::color::signal::S50);
    pub const S300: Rgba = Rgba::hex(crate::tokens::color::signal::S300);
    pub const S400: Rgba = Rgba::hex(crate::tokens::color::signal::S400);
    pub const S600: Rgba = Rgba::hex(crate::tokens::color::signal::S600);
    pub const S800: Rgba = Rgba::hex(crate::tokens::color::signal::S800);
    pub const S900: Rgba = Rgba::hex(crate::tokens::color::signal::S900);
    pub const S950: Rgba = Rgba::hex(crate::tokens::color::signal::S950);
}

pub mod amber {
    use super::Rgba;
    pub const A100: Rgba = Rgba::hex(crate::tokens::color::amber::A100);
    pub const A300: Rgba = Rgba::hex(crate::tokens::color::amber::A300);
    pub const A400: Rgba = Rgba::hex(crate::tokens::color::amber::A400);
    pub const A600: Rgba = Rgba::hex(crate::tokens::color::amber::A600);
    pub const A700: Rgba = Rgba::hex(crate::tokens::color::amber::A700);
    pub const A800: Rgba = Rgba::hex(crate::tokens::color::amber::A800);
    pub const A900: Rgba = Rgba::hex(crate::tokens::color::amber::A900);
}

pub mod red {
    use super::Rgba;
    pub const R100: Rgba = Rgba::hex(crate::tokens::color::red::R100);
    pub const R400: Rgba = Rgba::hex(crate::tokens::color::red::R400);
    pub const R600: Rgba = Rgba::hex(crate::tokens::color::red::R600);
    pub const R700: Rgba = Rgba::hex(crate::tokens::color::red::R700);
    pub const R800: Rgba = Rgba::hex(crate::tokens::color::red::R800);
    pub const R900: Rgba = Rgba::hex(crate::tokens::color::red::R900);
}

/// One theme's colors by role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub dark: bool,
    /// The window's ground: the sidebar, the rail and the title row, with
    /// the page one lifted sheet on it.
    pub ground: Rgba,
    /// A row on the ground, under the pointer.
    pub ground_hover: Rgba,
    /// What is set into the ground: the search field, a computer with no
    /// picture. Its words are the muted text, never the faint.
    pub ground_quiet: Rgba,
    /// The page.
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_sunken: Rgba,
    pub surface_hover: Rgba,
    pub border: Rgba,
    pub border_strong: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub live: Rgba,
    pub live_text: Rgba,
    pub live_soft: Rgba,
    pub warning: Rgba,
    pub warning_text: Rgba,
    pub warning_soft: Rgba,
    pub danger: Rgba,
    pub danger_text: Rgba,
    pub danger_soft: Rgba,
    pub on_danger: Rgba,
    /// Behind a dialog, with its alpha.
    pub backdrop: Rgba,
    /// Under something floating, with its alpha; none in the dark theme.
    pub shadow: Option<Rgba>,
    /// The 1-point line inside a picture's edge, with its alpha, so a
    /// white screen still ends on a white card.
    pub picture_edge: Rgba,
    pub popover: Rgba,
    pub row_hover: Rgba,
    /// A pressed row or quiet button: one step past the hover.
    pub row_press: Rgba,
    /// A Quiet button's fill at rest where nothing hovers (touch) or
    /// where bare words would read as text (an action beside a heading),
    /// and pressed.
    pub quiet: Rgba,
    pub quiet_press: Rgba,
    pub danger_hover: Rgba,
}

pub const LIGHT: Theme = {
    use tokens::theme::light as T;
    Theme {
        dark: false,
        ground: Rgba::hex(T::GROUND),
        ground_hover: Rgba::hex(T::GROUND_HOVER),
        ground_quiet: Rgba::hex(T::GROUND_QUIET),
        background: Rgba::hex(T::BACKGROUND),
        surface: Rgba::hex(T::SURFACE),
        surface_sunken: Rgba::hex(T::SURFACE_SUNKEN),
        surface_hover: Rgba::hex(T::SURFACE_HOVER),
        border: Rgba::hex(T::BORDER),
        border_strong: Rgba::hex(T::BORDER_STRONG),
        text: Rgba::hex(T::TEXT),
        text_muted: Rgba::hex(T::TEXT_MUTED),
        text_faint: Rgba::hex(T::TEXT_FAINT),
        live: Rgba::hex(T::LIVE),
        live_text: Rgba::hex(T::LIVE_TEXT),
        live_soft: Rgba::hex(T::LIVE_SOFT),
        warning: Rgba::hex(T::WARNING),
        warning_text: Rgba::hex(T::WARNING_TEXT),
        warning_soft: Rgba::hex(T::WARNING_SOFT),
        danger: Rgba::hex(T::DANGER),
        danger_text: Rgba::hex(T::DANGER_TEXT),
        danger_soft: Rgba::hex(T::DANGER_SOFT),
        on_danger: Rgba::hex(T::ON_DANGER),
        popover: Rgba::hex(T::POPOVER),
        row_hover: Rgba::hex(T::ROW_HOVER),
        row_press: Rgba::hex(T::ROW_PRESS),
        danger_hover: Rgba::hex(T::DANGER_HOVER),
        quiet: Rgba::hex(T::QUIET),
        quiet_press: Rgba::hex(T::QUIET_PRESS),
        backdrop: Rgba::hex(T::backdrop::COLOR).alpha(T::backdrop::ALPHA),
        shadow: Some(Rgba::hex(T::shadow::COLOR).alpha(T::shadow::ALPHA)),
        picture_edge: Rgba::hex(T::picture_edge::COLOR).alpha(T::picture_edge::ALPHA),
    }
};

pub const DARK: Theme = {
    use tokens::theme::dark as T;
    Theme {
        dark: true,
        ground: Rgba::hex(T::GROUND),
        ground_hover: Rgba::hex(T::GROUND_HOVER),
        ground_quiet: Rgba::hex(T::GROUND_QUIET),
        background: Rgba::hex(T::BACKGROUND),
        surface: Rgba::hex(T::SURFACE),
        surface_sunken: Rgba::hex(T::SURFACE_SUNKEN),
        surface_hover: Rgba::hex(T::SURFACE_HOVER),
        border: Rgba::hex(T::BORDER),
        border_strong: Rgba::hex(T::BORDER_STRONG),
        text: Rgba::hex(T::TEXT),
        text_muted: Rgba::hex(T::TEXT_MUTED),
        text_faint: Rgba::hex(T::TEXT_FAINT),
        live: Rgba::hex(T::LIVE),
        live_text: Rgba::hex(T::LIVE_TEXT),
        live_soft: Rgba::hex(T::LIVE_SOFT),
        warning: Rgba::hex(T::WARNING),
        warning_text: Rgba::hex(T::WARNING_TEXT),
        warning_soft: Rgba::hex(T::WARNING_SOFT),
        danger: Rgba::hex(T::DANGER),
        danger_text: Rgba::hex(T::DANGER_TEXT),
        danger_soft: Rgba::hex(T::DANGER_SOFT),
        on_danger: Rgba::hex(T::ON_DANGER),
        popover: Rgba::hex(T::POPOVER),
        row_hover: Rgba::hex(T::ROW_HOVER),
        row_press: Rgba::hex(T::ROW_PRESS),
        danger_hover: Rgba::hex(T::DANGER_HOVER),
        quiet: Rgba::hex(T::QUIET),
        quiet_press: Rgba::hex(T::QUIET_PRESS),
        backdrop: Rgba::hex(T::backdrop::COLOR).alpha(T::backdrop::ALPHA),
        shadow: None,
        picture_edge: Rgba::hex(T::picture_edge::COLOR).alpha(T::picture_edge::ALPHA),
    }
};

/// The ground around a computer's picture, where its shape is not the
/// window's or the screen's: graphite 950 in either theme, like the
/// bezel around a monitor, so the picture is the only thing lit. It fills
/// a full screen's bars and the room behind a picture on every platform.
pub const PICTURE_GROUND: Rgba = Rgba::hex(tokens::picture::GROUND);

/// The grays of the coast that stands where a computer has no last picture,
/// for one theme, by the names `pace_client::CoastFill` has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoastColors {
    pub sky: Rgba,
    pub sun: Rgba,
    pub far: Rgba,
    pub middle: Rgba,
    pub sea: Rgba,
    pub glint: Rgba,
    pub headland: Rgba,
    pub near: Rgba,
}

pub const COAST_LIGHT: CoastColors = {
    use tokens::coast::light as T;
    CoastColors {
        sky: Rgba::hex(T::SKY),
        sun: Rgba::hex(T::SUN),
        far: Rgba::hex(T::FAR),
        middle: Rgba::hex(T::MIDDLE),
        sea: Rgba::hex(T::SEA),
        glint: Rgba::hex(T::GLINT),
        headland: Rgba::hex(T::HEADLAND),
        near: Rgba::hex(T::NEAR),
    }
};

pub const COAST_DARK: CoastColors = {
    use tokens::coast::dark as T;
    CoastColors {
        sky: Rgba::hex(T::SKY),
        sun: Rgba::hex(T::SUN),
        far: Rgba::hex(T::FAR),
        middle: Rgba::hex(T::MIDDLE),
        sea: Rgba::hex(T::SEA),
        glint: Rgba::hex(T::GLINT),
        headland: Rgba::hex(T::HEADLAND),
        near: Rgba::hex(T::NEAR),
    }
};

/// The terminal drawer's colors for one theme: its ground, its text, the
/// cursor and the selection, Find's matches (the one shown is stronger),
/// and the sixteen colors programs name
/// (black, red, green, yellow, blue, magenta, cyan, white, then the
/// bright eight in the same order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalColors {
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
    pub find: Rgba,
    pub find_current: Rgba,
    pub ansi: [Rgba; 16],
}

pub const TERMINAL_LIGHT: TerminalColors = {
    use tokens::terminal::light as T;
    TerminalColors {
        background: Rgba::hex(T::BACKGROUND),
        foreground: Rgba::hex(T::FOREGROUND),
        cursor: Rgba::hex(T::CURSOR),
        selection: Rgba::hex(T::SELECTION),
        find: Rgba::hex(T::FIND),
        find_current: Rgba::hex(T::FIND_CURRENT),
        ansi: [
            Rgba::hex(T::BLACK),
            Rgba::hex(T::RED),
            Rgba::hex(T::GREEN),
            Rgba::hex(T::YELLOW),
            Rgba::hex(T::BLUE),
            Rgba::hex(T::MAGENTA),
            Rgba::hex(T::CYAN),
            Rgba::hex(T::WHITE),
            Rgba::hex(T::BRIGHT_BLACK),
            Rgba::hex(T::BRIGHT_RED),
            Rgba::hex(T::BRIGHT_GREEN),
            Rgba::hex(T::BRIGHT_YELLOW),
            Rgba::hex(T::BRIGHT_BLUE),
            Rgba::hex(T::BRIGHT_MAGENTA),
            Rgba::hex(T::BRIGHT_CYAN),
            Rgba::hex(T::BRIGHT_WHITE),
        ],
    }
};

pub const TERMINAL_DARK: TerminalColors = {
    use tokens::terminal::dark as T;
    TerminalColors {
        background: Rgba::hex(T::BACKGROUND),
        foreground: Rgba::hex(T::FOREGROUND),
        cursor: Rgba::hex(T::CURSOR),
        selection: Rgba::hex(T::SELECTION),
        find: Rgba::hex(T::FIND),
        find_current: Rgba::hex(T::FIND_CURRENT),
        ansi: [
            Rgba::hex(T::BLACK),
            Rgba::hex(T::RED),
            Rgba::hex(T::GREEN),
            Rgba::hex(T::YELLOW),
            Rgba::hex(T::BLUE),
            Rgba::hex(T::MAGENTA),
            Rgba::hex(T::CYAN),
            Rgba::hex(T::WHITE),
            Rgba::hex(T::BRIGHT_BLACK),
            Rgba::hex(T::BRIGHT_RED),
            Rgba::hex(T::BRIGHT_GREEN),
            Rgba::hex(T::BRIGHT_YELLOW),
            Rgba::hex(T::BRIGHT_BLUE),
            Rgba::hex(T::BRIGHT_MAGENTA),
            Rgba::hex(T::BRIGHT_CYAN),
            Rgba::hex(T::BRIGHT_WHITE),
        ],
    }
};

/// The accent a person chooses in Appearance. Ink is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Accent {
    #[default]
    Ink,
    Cobalt,
    Cyan,
    Violet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccentColors {
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub on_accent: Rgba,
    pub accent_soft: Rgba,
    pub accent_text: Rgba,
}

macro_rules! accent {
    ($t:path) => {{
        use $t as T;
        AccentColors {
            accent: Rgba::hex(T::ACCENT),
            accent_hover: Rgba::hex(T::ACCENT_HOVER),
            on_accent: Rgba::hex(T::ON_ACCENT),
            accent_soft: Rgba::hex(T::ACCENT_SOFT),
            accent_text: Rgba::hex(T::ACCENT_TEXT),
        }
    }};
}

impl Accent {
    pub const fn colors(self, dark: bool) -> AccentColors {
        match (self, dark) {
            (Accent::Ink, false) => accent!(tokens::accent::ink::light),
            (Accent::Ink, true) => accent!(tokens::accent::ink::dark),
            (Accent::Cobalt, false) => accent!(tokens::accent::cobalt::light),
            (Accent::Cobalt, true) => accent!(tokens::accent::cobalt::dark),
            (Accent::Cyan, false) => accent!(tokens::accent::cyan::light),
            (Accent::Cyan, true) => accent!(tokens::accent::cyan::dark),
            (Accent::Violet, false) => accent!(tokens::accent::violet::light),
            (Accent::Violet, true) => accent!(tokens::accent::violet::dark),
        }
    }
}

/// Which face a type style is set in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Host Grotesk: everything a person reads.
    Sans,
    /// Martian Mono narrowed (width 87.5): what is copied or compared.
    Mono,
    /// Martian Mono condensed (width 75): a long fingerprint.
    MonoLong,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle {
    pub size: f32,
    pub line: f32,
    /// 400, 500 or 600.
    pub weight: u16,
    pub face: Face,
    pub tracking: f32,
}

const fn style(size: f32, line: f32, weight: u16, face: Face, tracking: f32) -> TypeStyle {
    TypeStyle {
        size,
        line,
        weight,
        face,
        tracking,
    }
}

/// The type scale, in points.
pub mod text {
    use super::{Face::*, TypeStyle, style, tokens::type_scale as T};
    /// The lead card's name.
    pub const LEAD: TypeStyle = style(
        T::lead::SIZE,
        T::lead::LINE,
        T::lead::WEIGHT as u16,
        Sans,
        T::lead::TRACKING,
    );
    /// A page's title.
    pub const DISPLAY: TypeStyle = style(
        T::display::SIZE,
        T::display::LINE,
        T::display::WEIGHT as u16,
        Sans,
        T::display::TRACKING,
    );
    /// A dialog's title, a section.
    pub const TITLE: TypeStyle = style(
        T::title::SIZE,
        T::title::LINE,
        T::title::WEIGHT as u16,
        Sans,
        T::title::TRACKING,
    );
    /// A card's name.
    pub const HEADING: TypeStyle = style(
        T::heading::SIZE,
        T::heading::LINE,
        T::heading::WEIGHT as u16,
        Sans,
        T::heading::TRACKING,
    );
    /// Sentences.
    pub const BODY: TypeStyle = style(
        T::body::SIZE,
        T::body::LINE,
        T::body::WEIGHT as u16,
        Sans,
        T::body::TRACKING,
    );
    /// Buttons, tabs, field labels.
    pub const LABEL: TypeStyle = style(
        T::label::SIZE,
        T::label::LINE,
        T::label::WEIGHT as u16,
        Sans,
        T::label::TRACKING,
    );
    /// Secondary lines, hints.
    pub const SMALL: TypeStyle = style(
        T::small::SIZE,
        T::small::LINE,
        T::small::WEIGHT as u16,
        Sans,
        T::small::TRACKING,
    );
    /// The word beside a lamp.
    pub const STATUS: TypeStyle = style(
        T::status::SIZE,
        T::status::LINE,
        T::status::WEIGHT as u16,
        Sans,
        T::status::TRACKING,
    );
    /// A sidebar's status and headings.
    pub const CAPTION: TypeStyle = style(
        T::caption::SIZE,
        T::caption::LINE,
        T::caption::WEIGHT as u16,
        Sans,
        T::caption::TRACKING,
    );
    /// Anything copied.
    pub const CODE: TypeStyle = style(
        T::code::SIZE,
        T::code::LINE,
        T::code::WEIGHT as u16,
        Mono,
        0.0,
    );
    /// The terminal's grid: Code's face on a tighter line, so box drawing
    /// and a full screen of text sit close. Bold is Medium.
    pub const TERMINAL: TypeStyle = style(
        T::terminal::SIZE,
        T::terminal::LINE,
        T::terminal::WEIGHT as u16,
        Mono,
        0.0,
    );
    pub const PAIRING_CODE: TypeStyle = style(
        T::pairing_code::SIZE,
        T::pairing_code::LINE,
        T::pairing_code::WEIGHT as u16,
        Mono,
        T::pairing_code::TRACKING,
    );
    /// A key cap's name in text (a tooltip, a menu).
    pub const KEY_NAME: TypeStyle = style(
        T::key_name::SIZE,
        T::key_name::LINE,
        T::key_name::WEIGHT as u16,
        Sans,
        T::key_name::TRACKING,
    );
    /// A key's fingerprint, compared whole: the narrow Mono cut.
    pub const FINGERPRINT: TypeStyle = style(
        T::fingerprint::SIZE,
        T::fingerprint::LINE,
        T::fingerprint::WEIGHT as u16,
        MonoLong,
        0.0,
    );
}

/// Gaps: the 4-point grid.
pub mod space {
    pub use crate::tokens::space::*;
}

pub mod radius {
    /// Fully round.
    pub use crate::tokens::radius::{BAR, CARD, CONTROL, KEY, LAMP, LEAD, PAGE, PANEL, ROW, SHEET};
    /// The least a nested corner is.
    pub const CONCENTRIC_FLOOR: f32 = KEY;

    /// A corner `inset` inside a `parent` corner, so both turn about one
    /// center (`brand/README.md`, "Concentric Corners").
    pub const fn concentric(parent: f32, inset: f32) -> f32 {
        let nested = parent - inset;
        if nested > CONCENTRIC_FLOOR {
            nested
        } else {
            CONCENTRIC_FLOOR
        }
    }
}

/// The kit's continuous corner (`brand/README.md`, "Continuous Corners"):
/// `|x/e|^n + |y/e|^n = 1` in a box of side `e` at each corner, which
/// crosses the diagonal where a circle of the same radius would.
pub mod corner {
    use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2, LN_2};

    /// The smallest radius that is continuous; under it, a circle.
    pub const FROM: f32 = crate::tokens::radius::continuous::FROM;
    /// The curve's box, as a share of the radius.
    pub const EXTENT: f32 = crate::tokens::radius::continuous::EXTENT;

    /// The box and exponent of a corner of `radius` on a shape whose
    /// shorter side is `short`, both in points. A fully round end, and a
    /// corner under [`FROM`], is a circle.
    pub fn curve(radius: f32, short: f32) -> (f32, f32) {
        let half = (short / 2.0).max(0.0);
        let r = radius.clamp(0.0, half);
        if r < FROM || r >= half {
            return (r, 2.0);
        }
        let e = (EXTENT * r).min(half);
        (e, LN_2 / -(1.0 - (1.0 - FRAC_1_SQRT_2) * r / e).ln())
    }

    /// Signed distance from the edge of a box centered at the origin,
    /// negative inside. `unit` is pixels to a point, for sizes in pixels.
    pub fn distance(x: f32, y: f32, half_w: f32, half_h: f32, radius: f32, unit: f32) -> f32 {
        let unit = unit.max(0.01);
        let (e, n) = curve(radius / unit, 2.0 * half_w.min(half_h) / unit);
        let e = e * unit;
        let (qx, qy) = (x.abs() - (half_w - e), y.abs() - (half_h - e));
        if qx > 0.0 && qy > 0.0 {
            (qx.powf(n) + qy.powf(n)).powf(1.0 / n) - e
        } else {
            qx.max(qy) - e
        }
    }

    /// The outline of a rectangle, clockwise from its top left corner's
    /// start, with `radii` for the top left, top right, bottom right and
    /// bottom left in points. `scale` is pixels to a point, which sets how
    /// finely each corner is drawn.
    pub fn outline(min: [f32; 2], max: [f32; 2], radii: [f32; 4], scale: f32) -> Vec<[f32; 2]> {
        let short = (max[0] - min[0]).min(max[1] - min[1]);
        let corners = [
            ([min[0], min[1]], 1.0, 1.0),
            ([max[0], min[1]], -1.0, 1.0),
            ([max[0], max[1]], -1.0, -1.0),
            ([min[0], max[1]], 1.0, -1.0),
        ];
        let mut out = Vec::with_capacity(48);
        for (i, (at, sx, sy)) in corners.into_iter().enumerate() {
            let (e, n) = curve(radii[i], short);
            if e <= 0.0 {
                out.push(at);
                continue;
            }
            let (cx, cy) = (at[0] + sx * e, at[1] + sy * e);
            let steps = (((e * scale).sqrt() * 2.5).ceil() as usize).clamp(3, 24);
            for s in 0..=steps {
                let t = s as f32 / steps as f32 * FRAC_PI_2;
                let (c, d) = (
                    t.cos().max(0.0).powf(2.0 / n),
                    t.sin().max(0.0).powf(2.0 / n),
                );
                let (a, b) = if i % 2 == 0 { (c, d) } else { (d, c) };
                out.push([cx - sx * e * a, cy - sy * e * b]);
            }
        }
        out
    }
}

/// The sizes of controls, rows and cards under a pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    pub control: f32,
    pub row: f32,
    pub card_padding: f32,
    pub gap: f32,
}

pub const COMFORTABLE: Density = {
    use tokens::density::comfortable as T;
    Density {
        control: T::CONTROL,
        row: T::ROW,
        card_padding: T::CARD_PADDING,
        gap: T::GAP,
    }
};
pub mod size {
    pub use crate::tokens::size::*;
}
/// Each component's own sizes, by its name in `brand/README.md`.
pub use tokens::{bar, card, chips, lead, notice, rail, sidebar, strip, table};

/// Shadows, light theme only: x offset, y offset, blur.
pub mod elevation {
    pub const POPOVER_SHADOW: [f32; 3] = crate::tokens::elevation::popover::light::SHADOW;
    pub const SHEET_SHADOW: [f32; 3] = crate::tokens::elevation::sheet::light::SHADOW;
}

/// `brand/README.md`, "Motion". `scripts/check-docs.py` holds these to
/// `tokens.json`.
pub mod motion {
    use crate::tokens::motion as T;
    /// The one curve, as CSS `cubic-bezier` control points.
    pub const EASING: [f32; 4] = T::EASING;
    /// Milliseconds: a state (hover, a press let go, a lamp changing).
    pub const STATE: u32 = T::duration::STATE;
    /// Something that moves: a switch's thumb, the tab block, rows making
    /// room.
    pub const MOVE: u32 = T::duration::MOVE;
    /// Something arriving: a menu, a dialog, a notice, the first picture.
    pub const ENTER: u32 = T::duration::ENTER;
    /// Something floating leaving: a fade.
    pub const LEAVE: u32 = T::duration::LEAVE;
    /// Everything, with reduced motion on: a fade.
    pub const REDUCED: u32 = T::duration::REDUCED;
    /// How far something floating travels as it arrives, in points.
    pub const RISE: f32 = T::enter::RISE;
    /// How far a press sinks under a finger: the longer side comes in this
    /// many points at each end.
    pub const SINK: f32 = T::press::SINK;
    /// The spinner's one turn, and with reduced motion on.
    pub const SPINNER_TURN: u32 = T::spinner::TURN;
    pub const SPINNER_REDUCED: u32 = T::spinner::REDUCED;
    /// How long Copy reads "Copied".
    pub const COPIED: u32 = T::COPIED;

    /// The curve at `t` (0 to 1): the bezier's y where its x is `t`.
    pub fn ease(t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let [x1, y1, x2, y2] = EASING;
        let bezier = |a: f32, b: f32, s: f32| {
            let u = 1.0 - s;
            3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
        };
        // Bisection on x, which rises monotonically for this curve.
        let (mut lo, mut hi) = (0.0f32, 1.0f32);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if bezier(x1, x2, mid) < t {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        bezier(y1, y2, (lo + hi) / 2.0)
    }
}

/// Text Size in Appearance. Sizes are rounded to a whole point after
/// scaling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextSize {
    Small,
    #[default]
    Default,
    Large,
    Larger,
    Largest,
}

impl TextSize {
    pub const fn scale(self) -> f32 {
        match self {
            TextSize::Small => crate::tokens::text_scale::SMALL,
            TextSize::Default => crate::tokens::text_scale::DEFAULT,
            TextSize::Large => crate::tokens::text_scale::LARGE,
            TextSize::Larger => crate::tokens::text_scale::LARGER,
            TextSize::Largest => crate::tokens::text_scale::LARGEST,
        }
    }

    /// A size in points at this setting.
    pub fn apply(self, points: f32) -> f32 {
        (points * self.scale()).round()
    }
}

/// The kit's static font files (`brand/fonts/static/`), embedded: the
/// interface face (Host Grotesk) and Martian Mono. All are under the SIL
/// Open Font License 1.1 (`brand/fonts/*-OFL.txt`). Swapping the
/// interface face is a change of these files and `tokens.json`.
pub mod fonts {
    pub static SANS_REGULAR: &[u8] =
        include_bytes!("../../../brand/fonts/static/HostGrotesk-Regular.ttf");
    pub static SANS_MEDIUM: &[u8] =
        include_bytes!("../../../brand/fonts/static/HostGrotesk-Medium.ttf");
    pub static SANS_SEMIBOLD: &[u8] =
        include_bytes!("../../../brand/fonts/static/HostGrotesk-SemiBold.ttf");
    pub static MARTIAN_MONO_NARROW_REGULAR: &[u8] =
        include_bytes!("../../../brand/fonts/static/MartianMonoNarrow-Regular.ttf");
    pub static MARTIAN_MONO_NARROW_MEDIUM: &[u8] =
        include_bytes!("../../../brand/fonts/static/MartianMonoNarrow-Medium.ttf");
    pub static MARTIAN_MONO_CONDENSED_REGULAR: &[u8] =
        include_bytes!("../../../brand/fonts/static/MartianMonoCondensed-Regular.ttf");

    /// Fallbacks for what the kit's two faces lack, never the face of any
    /// text of the app's own: Symbols Nerd Font Mono (MIT, with each icon
    /// set under its own permissive license) for Powerline and Nerd Font
    /// symbols in the terminal, and Noto Emoji (SIL Open Font License),
    /// one color, for emoji. Their licenses are beside them in
    /// `brand/fonts/`.
    pub static SYMBOLS: &[u8] =
        include_bytes!("../../../brand/fonts/SymbolsNerdFontMono-Regular.ttf");
    pub static EMOJI: &[u8] = include_bytes!("../../../brand/fonts/NotoEmoji[wght].ttf");
}

/// The program icon, as the kit draws it (`brand/icon/png/`).
pub mod icon {
    pub static PNG_256: &[u8] = include_bytes!("../../../brand/icon/png/app-icon-256.png");
}

/// The tray's mark, as `brand/build.py` draws it (`brand/icon/tray/`):
/// plain, or with the p's counter lit while someone is connected.
pub mod tray {
    macro_rules! drawn {
        ($name:literal) => {
            include_bytes!(concat!("../../../brand/icon/tray/", $name)).as_slice()
        };
    }

    /// The sizes drawn, in pixels. Each double is the same drawing.
    pub const SIDES: [u32; 8] = [16, 20, 22, 24, 32, 40, 44, 48];

    /// The tile and p at `side`, one of [`SIDES`].
    pub fn png(side: u32, connected: bool) -> Option<&'static [u8]> {
        Some(match (side, connected) {
            (16, false) => drawn!("tray-16.png"),
            (20, false) => drawn!("tray-20.png"),
            (22, false) => drawn!("tray-22.png"),
            (24, false) => drawn!("tray-24.png"),
            (32, false) => drawn!("tray-32.png"),
            (40, false) => drawn!("tray-40.png"),
            (44, false) => drawn!("tray-44.png"),
            (48, false) => drawn!("tray-48.png"),
            (16, true) => drawn!("tray-connected-16.png"),
            (20, true) => drawn!("tray-connected-20.png"),
            (22, true) => drawn!("tray-connected-22.png"),
            (24, true) => drawn!("tray-connected-24.png"),
            (32, true) => drawn!("tray-connected-32.png"),
            (40, true) => drawn!("tray-connected-40.png"),
            (44, true) => drawn!("tray-connected-44.png"),
            (48, true) => drawn!("tray-connected-48.png"),
            _ => return None,
        })
    }

    /// A Mac's menu bar: the bare p, black on clear, for a template image.
    pub static MENU_BAR: &[u8] = drawn!("menu-bar.png");
    /// What lies over that template while someone is connected: the lit
    /// counter and a little of its light, with the letter cut out.
    pub static MENU_BAR_LAMP: &[u8] = drawn!("menu-bar-lamp.png");
}
