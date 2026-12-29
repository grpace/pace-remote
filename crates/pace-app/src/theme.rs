//! The kit's tokens (`pace_brand`, from `brand/tokens.json`) as egui
//! colors, fonts and styles, and the Appearance a person chose: theme and
//! text size. Pages and widgets take every
//! color, size and timing from here; nothing else defines one.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Margin, Shadow,
    Stroke, Style, TextStyle, Theme, Visuals,
};
use pace_brand as kit;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub use kit::{radius, size, space};

/// The theme a person chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextSizeChoice {
    Small,
    #[default]
    Default,
    Large,
    Larger,
    Largest,
}

impl TextSizeChoice {
    pub const ALL: [TextSizeChoice; 5] = [
        Self::Small,
        Self::Default,
        Self::Large,
        Self::Larger,
        Self::Largest,
    ];

    pub fn kit(self) -> kit::TextSize {
        match self {
            Self::Small => kit::TextSize::Small,
            Self::Default => kit::TextSize::Default,
            Self::Large => kit::TextSize::Large,
            Self::Larger => kit::TextSize::Larger,
            Self::Largest => kit::TextSize::Largest,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Default => "Default",
            Self::Large => "Large",
            Self::Larger => "Larger",
            Self::Largest => "Largest",
        }
    }
}

/// Everything Appearance holds, remembered in the app's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub text_size: TextSizeChoice,
}

impl Appearance {
    /// The kit's sizes, with a control and a row never shorter than a
    /// label's line plus 4 above and below: at a larger Text Size they
    /// grow instead of crowding their words.
    pub fn density(&self) -> kit::Density {
        let mut d = kit::COMFORTABLE;
        let fit = Type::Label.line_at(self.text_size) + space::S1 * 2.0;
        d.control = d.control.max(fit);
        d.row = d.row.max(fit);
        d
    }
}

/// Every color a screen draws with, for one theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// The window's ground (the sidebar and the title row), a row on it
    /// under the pointer, and what is set into it (the search field, a
    /// computer with no picture).
    pub ground: Color32,
    pub ground_hover: Color32,
    pub ground_quiet: Color32,
    /// The page: one sheet on the ground.
    pub background: Color32,
    pub surface: Color32,
    pub sunken: Color32,
    pub surface_hover: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub live: Color32,
    pub live_soft: Color32,
    pub warning: Color32,
    pub warning_text: Color32,
    pub warning_soft: Color32,
    pub danger: Color32,
    pub danger_text: Color32,
    pub danger_soft: Color32,
    pub on_danger: Color32,
    pub danger_hover: Color32,
    pub backdrop: Color32,
    pub shadow: Option<Color32>,
    pub popover: Color32,
    /// The line inside a computer's last picture, at its edge.
    pub picture_edge: Color32,
    pub row_hover: Color32,
    pub row_press: Color32,
    /// A Quiet button's fill at rest where bare words would read as text
    /// (an action beside a heading or a step), and pressed.
    pub quiet: Color32,
    pub quiet_press: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub on_accent: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
}

pub fn color(c: kit::Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.0, c.1, c.2, c.3)
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let t = if dark { kit::DARK } else { kit::LIGHT };
        let a = kit::Accent::Ink.colors(dark);
        Self {
            dark,
            ground: color(t.ground),
            ground_hover: color(t.ground_hover),
            ground_quiet: color(t.ground_quiet),
            background: color(t.background),
            surface: color(t.surface),
            sunken: color(t.surface_sunken),
            surface_hover: color(t.surface_hover),
            border: color(t.border),
            border_strong: color(t.border_strong),
            text: color(t.text),
            muted: color(t.text_muted),
            faint: color(t.text_faint),
            live: color(t.live),
            live_soft: color(t.live_soft),
            warning: color(t.warning),
            warning_text: color(t.warning_text),
            warning_soft: color(t.warning_soft),
            danger: color(t.danger),
            danger_text: color(t.danger_text),
            danger_soft: color(t.danger_soft),
            on_danger: color(t.on_danger),
            danger_hover: color(t.danger_hover),
            backdrop: color(t.backdrop),
            shadow: t.shadow.map(color),
            popover: color(t.popover),
            picture_edge: color(t.picture_edge),
            row_hover: color(t.row_hover),
            row_press: color(t.row_press),
            quiet: color(t.quiet),
            quiet_press: color(t.quiet_press),
            accent: color(a.accent),
            accent_hover: color(a.accent_hover),
            on_accent: color(a.on_accent),
            accent_soft: color(a.accent_soft),
            accent_text: color(a.accent_text),
        }
    }

    /// The light theme's neutral shadow under something floating, or none
    /// in the dark theme, where a floating thing has the strong border.
    pub fn float_shadow(&self, sheet: bool) -> Shadow {
        let [x, y, blur] = if sheet {
            kit::elevation::SHEET_SHADOW
        } else {
            kit::elevation::POPOVER_SHADOW
        };
        match self.shadow {
            Some(color) => Shadow {
                offset: [x as i8, y as i8],
                blur: blur as u8,
                spread: 0,
                color,
            },
            None => Shadow::NONE,
        }
    }

    /// The border of something floating: the border in the light theme,
    /// the strong border in the dark.
    pub fn float_border(&self) -> Color32 {
        if self.dark {
            self.border_strong
        } else {
            self.border
        }
    }
}

fn look_id() -> Id {
    Id::unique("pace-remote-appearance")
}

/// The Appearance in effect.
pub fn appearance(ctx: &egui::Context) -> Appearance {
    ctx.data(|d| d.get_temp(look_id())).unwrap_or_default()
}

pub fn palette(ctx: &egui::Context) -> Palette {
    let dark = ctx.data(|d| d.get_temp(room_id())).unwrap_or(false);
    Palette::new(dark || ctx.theme() == Theme::Dark)
}

fn room_id() -> Id {
    Id::unique("over-a-screen")
}

/// Draws `add` in the dark theme's colors whatever the theme: what floats
/// over a computer's screen (the Session Bar, its menus), as in the
/// viewer's window, where the ground is the picture's in both.
pub fn over_a_screen<R>(ctx: &egui::Context, add: impl FnOnce() -> R) -> R {
    let was = ctx.data(|d| d.get_temp(room_id())).unwrap_or(false);
    ctx.data_mut(|d| d.insert_temp(room_id(), true));
    let out = add();
    ctx.data_mut(|d| d.insert_temp(room_id(), was));
    out
}

/// The kit's sizes, grown to fit the Text Size.
pub fn density(ctx: &egui::Context) -> kit::Density {
    appearance(ctx).density()
}

/// The kit's type styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Type {
    /// The name on Home's lead card.
    Lead,
    Display,
    Title,
    Heading,
    Body,
    Label,
    /// Label in SemiBold: a button's words, a computer's name in a row.
    Strong,
    /// Body's size in SemiBold: the computer's name in the strip.
    Name,
    Small,
    Status,
    /// The sidebar's statuses and headings.
    Caption,
    Code,
    /// Code in Medium: a key cap's name in Mono, a pairing code.
    CodeMedium,
    PairingCode,
    /// The key cap's name: 12-point Medium.
    Key,
    /// A key's fingerprint, compared whole: the narrow Mono cut (width 75).
    Fingerprint,
    /// The terminal's grid, and its bold (Medium).
    Terminal,
    TerminalBold,
}

impl Type {
    fn style(self) -> kit::TypeStyle {
        use kit::text::*;
        match self {
            Type::Lead => LEAD,
            Type::Display => DISPLAY,
            Type::Title => TITLE,
            Type::Heading => HEADING,
            Type::Body | Type::Name => BODY,
            Type::Label | Type::Strong => LABEL,
            Type::Small => SMALL,
            Type::Status => STATUS,
            Type::Caption => CAPTION,
            Type::Code | Type::CodeMedium => CODE,
            Type::Terminal | Type::TerminalBold => TERMINAL,
            Type::PairingCode => PAIRING_CODE,
            Type::Key => KEY_NAME,
            Type::Fingerprint => FINGERPRINT,
        }
    }

    fn family(self) -> &'static str {
        let s = self.style();
        match (s.face, s.weight, self) {
            (_, _, Type::CodeMedium | Type::PairingCode | Type::TerminalBold) => MONO_MEDIUM,
            (_, _, Type::Strong | Type::Name) => SEMIBOLD,
            (kit::Face::Mono, _, _) => MONO,
            (kit::Face::MonoLong, _, _) => MONO_LONG,
            (kit::Face::Sans, 600, _) => SEMIBOLD,
            (kit::Face::Sans, 500, _) => MEDIUM,
            (kit::Face::Sans, _, _) => REGULAR,
        }
    }

    /// The size in points at the chosen Text Size.
    pub fn size_at(self, text: TextSizeChoice) -> f32 {
        text.kit().apply(self.style().size)
    }

    /// The tracking in points at the chosen Text Size: a little tighter
    /// for the largest styles, by the same share at every size.
    pub fn tracking_at(self, text: TextSizeChoice) -> f32 {
        let s = self.style();
        s.tracking * self.size_at(text) / s.size
    }

    /// The line height in points at the chosen Text Size.
    pub fn line_at(self, text: TextSizeChoice) -> f32 {
        text.kit().apply(self.style().line)
    }
}

// The interface face's families, whichever face `pace_brand` embeds.
const REGULAR: &str = "sans";
const MEDIUM: &str = "sans-medium";
const SEMIBOLD: &str = "sans-semibold";
const MONO: &str = "mono";
const MONO_MEDIUM: &str = "mono-medium";
const MONO_LONG: &str = "mono-long";

/// A type style as a font, at the chosen Text Size.
pub fn font(ctx: &egui::Context, t: Type) -> FontId {
    FontId::new(
        t.size_at(appearance(ctx).text_size),
        FontFamily::Name(t.family().into()),
    )
}

/// A type style's tracking, at the chosen Text Size.
pub fn tracking(ctx: &egui::Context, t: Type) -> f32 {
    t.tracking_at(appearance(ctx).text_size)
}

/// A type style's line height, at the chosen Text Size.
pub fn line(ctx: &egui::Context, t: Type) -> f32 {
    t.line_at(appearance(ctx).text_size)
}

// ---------------------------------------------------------------- Motion
//
// The kit's one helper for movement in the app (brand/README.md,
// "Motion"): every fade, glide, press and crossfade takes its time and
// curve from `pace_viewer::motion`, which the viewer shares. Each asks for
// frames only while it moves.

/// The kinds of change: a state (120), a move (180), an arrival (220,
/// leaving in 120).
pub use pace_viewer::motion::Kind as Motion;
use pace_viewer::motion::Tween;

/// A tween kept between passes, and the pass it was last asked for in.
#[derive(Clone, Copy)]
struct Kept {
    tween: Tween,
    seen: u64,
}

/// `id`'s value on its way to `target` over `seconds`. Where nothing was
/// before it starts at `first`, and with `fresh` it also starts there
/// again after a pass that did not ask for it (a dialog opened again).
fn tween(ctx: &egui::Context, id: Id, target: f32, first: f32, fresh: bool, seconds: f32) -> f32 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let (value, moving) = ctx.data_mut(|d| {
        let kept = d.get_temp_mut_or_insert_with(id, || Kept {
            tween: Tween::at(first),
            seen: pass,
        });
        if fresh && kept.seen + 1 < pass {
            kept.tween.jump(first);
        }
        kept.seen = pass;
        kept.tween.go(target, now, seconds);
        (kept.tween.value(now), kept.tween.moving(now))
    });
    if moving {
        ctx.request_repaint();
    }
    value
}

/// 0 to 1 toward `on`, on the kit's curve: toward 1 in `m`'s time, back in
/// the same, or in the Leave fade for an arrival. Where nothing was before
/// it is at `on` at once.
pub fn animate(ctx: &egui::Context, id: Id, on: bool, m: Motion) -> f32 {
    let target = if on { 1.0 } else { 0.0 };
    tween(
        ctx,
        id,
        target,
        target,
        false,
        pace_viewer::motion::seconds(m, on),
    )
}

/// 0 to 1 from the pass something was first drawn in (or drawn again
/// after it was away): an arrival fading in.
pub fn appear(ctx: &egui::Context, id: Id, m: Motion) -> f32 {
    tween(
        ctx,
        id,
        1.0,
        0.0,
        true,
        pace_viewer::motion::seconds(m, true),
    )
}

/// 0 to 1 for a row, card or tab in a page: from 0 when it is `new` (it
/// was not in its list a pass ago), and otherwise wherever it was, so a
/// page that opens with its rows shows them as they are.
pub fn arrive(ctx: &egui::Context, id: Id, new: bool) -> f32 {
    if new {
        let seen = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Kept {
                    tween: Tween::at(0.0),
                    seen,
                },
            )
        });
    }
    tween(
        ctx,
        id,
        1.0,
        1.0,
        false,
        pace_viewer::motion::seconds(Motion::Enter, true),
    )
}

/// How a list changed since the pass before: which of `keys` are new to
/// it, and whether its rows are on their way to new places (its set or
/// order changed a moment ago). A list seen for the first time, or again
/// after it was away, has nothing new and nothing moving.
pub fn list_changes<K>(ctx: &egui::Context, id: Id, keys: Vec<K>) -> (Vec<bool>, bool)
where
    K: Clone + PartialEq + Send + Sync + 'static,
{
    #[derive(Clone)]
    struct Seen<K> {
        keys: Vec<K>,
        pass: u64,
        changed_at: f64,
    }
    let pass = ctx.cumulative_pass_nr();
    let now = ctx.input(|i| i.time);
    let window = pace_viewer::motion::seconds(Motion::Move, true) as f64 + 0.05;
    ctx.data_mut(|d| {
        let last = d.get_temp::<Seen<K>>(id);
        let continued = last.as_ref().filter(|l| l.pass + 1 >= pass);
        let new = keys
            .iter()
            .map(|k| continued.is_some_and(|l| !l.keys.contains(k)))
            .collect();
        let changed_at = match continued {
            Some(l) if l.keys != keys => now,
            Some(l) => l.changed_at,
            None => f64::NEG_INFINITY,
        };
        d.insert_temp(
            id,
            Seen {
                keys,
                pass,
                changed_at,
            },
        );
        (new, now - changed_at < window)
    })
}

/// A position moving to `target` on the kit's curve. With reduced motion a
/// thing does not travel: it is at its place.
pub fn glide(ctx: &egui::Context, id: Id, target: f32) -> f32 {
    if !pace_viewer::motion::travels() {
        return target;
    }
    tween(
        ctx,
        id,
        target,
        target,
        false,
        pace_viewer::motion::seconds(Motion::Move, true),
    )
}

/// A rectangle laid out at `rect`, drawn where it was on its way there:
/// a row or a card making room, measured from `origin` (the top left of
/// what scrolls), so a scroll moves it at once. Only while `moving` (the
/// set or its order changed) does it travel; otherwise it is at its
/// place, as when the window is resized.
pub fn slide(
    ctx: &egui::Context,
    id: Id,
    origin: egui::Pos2,
    rect: egui::Rect,
    moving: bool,
) -> egui::Rect {
    let at = rect.min - origin;
    let (x, y) = (id.with("slide-x"), id.with("slide-y"));
    if !moving || !pace_viewer::motion::travels() {
        ctx.data_mut(|d| {
            for (id, v) in [(x, at.x), (y, at.y)] {
                if let Some(mut kept) = d.get_temp::<Kept>(id) {
                    kept.tween.jump(v);
                    d.insert_temp(id, kept);
                }
            }
        });
        // Kept from now, for the next change.
        glide(ctx, x, at.x);
        glide(ctx, y, at.y);
        return rect;
    }
    let to = origin + egui::vec2(glide(ctx, x, at.x), glide(ctx, y, at.y));
    egui::Rect::from_min_size(to, rect.size())
}

/// A press: 1 at once while `down`, easing back to 0 in a state's time
/// when let go (brand/README.md, "Motion": the press is instant, its
/// release eased).
pub fn press(ctx: &egui::Context, id: Id, down: bool) -> f32 {
    if down {
        // Read before taking the context's data: the context is not
        // asked for anything while that is held.
        let seen = ctx.cumulative_pass_nr();
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Kept {
                    tween: Tween::at(1.0),
                    seen,
                },
            )
        });
        return 1.0;
    }
    tween(
        ctx,
        id,
        0.0,
        0.0,
        false,
        pace_viewer::motion::seconds(Motion::State, false),
    )
}

/// While `value` has just changed: what it was, and how far (0 to 1) the
/// crossfade to the new one has gone. A word, a lamp, an icon that changes
/// in place crossfades in a state's time.
pub fn changed<T>(ctx: &egui::Context, id: Id, value: &T) -> Option<(T, f32)>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    #[derive(Clone)]
    struct Swap<T> {
        was: Option<T>,
        now: T,
        at: f64,
    }
    let time = ctx.input(|i| i.time);
    let length = pace_viewer::motion::seconds(Motion::State, true) as f64;
    let swap = ctx.data_mut(|d| {
        let s = d.get_temp_mut_or_insert_with(id, || Swap {
            was: None,
            now: value.clone(),
            at: f64::NEG_INFINITY,
        });
        if s.now != *value {
            s.was = Some(std::mem::replace(&mut s.now, value.clone()));
            s.at = time;
        }
        let t = ((time - s.at) / length).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            s.was = None;
        }
        s.was.clone().map(|was| (was, kit::motion::ease(t)))
    });
    if swap.is_some() {
        ctx.request_repaint();
    }
    swap
}

/// Loads the kit's fonts and applies an Appearance: both themes' styles,
/// and the theme to follow.
pub fn install_fonts(ctx: &egui::Context) {
    use kit::fonts::*;
    let mut fonts = FontDefinitions::empty();
    for (name, data) in [
        (REGULAR, SANS_REGULAR),
        (MEDIUM, SANS_MEDIUM),
        (SEMIBOLD, SANS_SEMIBOLD),
        (MONO, MARTIAN_MONO_NARROW_REGULAR),
        (MONO_MEDIUM, MARTIAN_MONO_NARROW_MEDIUM),
        (MONO_LONG, MARTIAN_MONO_CONDENSED_REGULAR),
        (FALLBACK_SYMBOLS, SYMBOLS),
        (FALLBACK_EMOJI, EMOJI),
    ] {
        fonts.font_data.insert(
            name.into(),
            Arc::new(FontData::from_static(data).tweak(seat(name))),
        );
    }
    // Each family falls back to the interface face, then Mono, then the
    // symbols and emoji fallbacks, for a glyph it lacks.
    let tail = [REGULAR, MONO, FALLBACK_SYMBOLS, FALLBACK_EMOJI];
    for name in [REGULAR, MEDIUM, SEMIBOLD, MONO, MONO_MEDIUM, MONO_LONG] {
        let mut chain = vec![name.to_owned()];
        for fallback in tail {
            if fallback != name {
                chain.push(fallback.to_owned());
            }
        }
        fonts.families.insert(FontFamily::Name(name.into()), chain);
    }
    fonts.families.insert(
        FontFamily::Proportional,
        [REGULAR, MONO, FALLBACK_SYMBOLS, FALLBACK_EMOJI]
            .map(String::from)
            .to_vec(),
    );
    fonts.families.insert(
        FontFamily::Monospace,
        [MONO, REGULAR, FALLBACK_SYMBOLS, FALLBACK_EMOJI]
            .map(String::from)
            .to_vec(),
    );
    ctx.set_fonts(fonts);
    add_cjk_font(ctx);
}

/// The interface face a little up: egui rounds a line's height and its
/// baseline down the screen, which leaves words a pixel low beside an icon
/// or in a button.
fn seat(name: &str) -> egui::FontTweak {
    egui::FontTweak {
        y_offset_factor: if [REGULAR, MEDIUM, SEMIBOLD].contains(&name) {
            -0.05
        } else {
            0.0
        },
        ..Default::default()
    }
}

const FALLBACK_SYMBOLS: &str = "symbols-nerd-font-mono";
const FALLBACK_EMOJI: &str = "noto-emoji";

/// Chinese, Japanese and Korean: too large a font to ship (tens of
/// megabytes), so the system's own is added as the last fallback of every
/// family, read in the background so the window opens without waiting.
fn add_cjk_font(ctx: &egui::Context) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let Some((path, index)) = system_cjk_font() else {
            tracing::info!("no Chinese, Japanese or Korean font found on this system");
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        let families = [REGULAR, MEDIUM, SEMIBOLD, MONO, MONO_MEDIUM, MONO_LONG]
            .into_iter()
            .map(|n| FontFamily::Name(n.into()))
            .chain([FontFamily::Proportional, FontFamily::Monospace])
            .map(|family| egui::epaint::text::InsertFontFamily {
                family,
                priority: egui::epaint::text::FontPriority::Lowest,
            })
            .collect();
        ctx.add_font(egui::epaint::text::FontInsert {
            name: "system-cjk".into(),
            data,
            families,
        });
        tracing::debug!("added {} for Chinese, Japanese and Korean", path.display());
    });
}

/// A font on this system with Chinese, Japanese and Korean, a monospaced
/// one first, and its index in a collection.
fn system_cjk_font() -> Option<(std::path::PathBuf, u32)> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // fontconfig knows; asked for Japanese, it names a font with all
        // three in the common case (Noto Sans CJK, Source Han).
        for pattern in ["monospace:lang=ja", ":lang=ja", ":lang=zh-cn"] {
            let out = std::process::Command::new("fc-match")
                .args(["-f", "%{file}:%{index}", pattern])
                .output()
                .ok()?;
            let text = String::from_utf8_lossy(&out.stdout);
            let (file, index) = text.rsplit_once(':')?;
            let lower = file.to_lowercase();
            if [
                "cjk", "han", "droid", "wqy", "ipa", "takao", "nanum", "unifont",
            ]
            .iter()
            .any(|n| lower.contains(n))
            {
                return Some((file.into(), index.trim().parse().unwrap_or(0)));
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        [
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
        ]
        .iter()
        .map(std::path::PathBuf::from)
        .find(|p| p.is_file())
        .map(|p| (p, 0))
    }
    #[cfg(windows)]
    {
        let dir = std::path::PathBuf::from(
            std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()),
        )
        .join("Fonts");
        [
            "msyh.ttc",
            "YuGothM.ttc",
            "msgothic.ttc",
            "malgun.ttf",
            "simsun.ttc",
        ]
        .iter()
        .map(|f| dir.join(f))
        .find(|p| p.is_file())
        .map(|p| (p, 0))
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

pub fn apply(ctx: &egui::Context, look: Appearance) {
    ctx.data_mut(|d| d.insert_temp(look_id(), look));
    ctx.set_style_of(Theme::Light, style(&Palette::new(false), &look));
    ctx.set_style_of(Theme::Dark, style(&Palette::new(true), &look));
    ctx.set_theme(match look.theme {
        ThemeChoice::Light => egui::ThemePreference::Light,
        ThemeChoice::Dark => egui::ThemePreference::Dark,
        ThemeChoice::System => egui::ThemePreference::System,
    });
}

fn style(p: &Palette, look: &Appearance) -> Style {
    let text = look.text_size;
    let at = |t: Type| FontId::new(t.size_at(text), FontFamily::Name(t.family().into()));
    let mut style = Style {
        text_styles: [
            (TextStyle::Heading, at(Type::Title)),
            (TextStyle::Body, at(Type::Body)),
            (TextStyle::Button, at(Type::Label)),
            (TextStyle::Small, at(Type::Small)),
            (TextStyle::Monospace, at(Type::Code)),
        ]
        .into(),
        ..Style::default()
    };
    let d = look.density();
    // egui's own arrivals (a menu's area fading in) take the kit's.
    style.animation_time = pace_viewer::motion::seconds(Motion::Enter, true);
    let s = &mut style.spacing;
    s.item_spacing = egui::vec2(space::S2, space::S2);
    s.button_padding = egui::vec2(space::S4, space::S2);
    s.interact_size = egui::vec2(space::S10, d.control);
    s.menu_margin = Margin::same(space::S1 as i8);
    s.window_margin = Margin::same(space::S6 as i8);
    s.text_edit_width = 320.0;
    s.icon_width = size::ICON;
    s.icon_spacing = space::S2;
    // The kit's scrollbar: 8 wide whether or not the pointer is on it,
    // its thumb in the strong border color (the widgets' fill below), not
    // the text color egui's floating style would give it.
    s.scroll.bar_width = 8.0;
    s.scroll.floating_width = 8.0;
    s.scroll.foreground_color = false;
    s.scroll.floating = true;
    s.scroll.bar_inner_margin = space::S1;
    s.scroll.bar_outer_margin = space::S0_5;
    s.scroll.floating_allocated_width = 0.0;
    s.scroll.dormant_handle_opacity = 0.0;
    s.scroll.active_handle_opacity = 1.0;
    s.scroll.interact_handle_opacity = 1.0;
    s.scroll.dormant_background_opacity = 0.0;
    s.scroll.active_background_opacity = 0.0;
    s.scroll.interact_background_opacity = 0.0;
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.5;
    style.interaction.show_tooltips_only_when_still = false;

    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = p.background;
    v.window_fill = p.popover;
    v.window_stroke = Stroke::new(size::BORDER, p.float_border());
    v.window_corner_radius = CornerRadius::same(radius::SHEET as u8);
    v.menu_corner_radius = CornerRadius::same(radius::PANEL as u8);
    v.window_shadow = p.float_shadow(true);
    v.popup_shadow = p.float_shadow(false);
    v.weak_text_color = Some(p.faint);
    v.override_text_color = Some(p.text);
    v.extreme_bg_color = p.surface;
    v.text_edit_bg_color = Some(p.surface);
    v.faint_bg_color = p.sunken;
    v.code_bg_color = p.sunken;
    v.hyperlink_color = p.accent_text;
    v.warn_fg_color = p.warning_text;
    v.error_fg_color = p.danger_text;
    v.selection.bg_fill = p.accent_soft;
    v.selection.stroke = Stroke::new(size::FOCUS_RING, p.accent);
    v.text_cursor.stroke = Stroke::new(2.0, p.text);
    v.handle_shape = egui::style::HandleShape::Circle;

    let control = CornerRadius::same(radius::CONTROL as u8);
    let w = &mut v.widgets;
    for (state, fill, stroke) in [
        (&mut w.noninteractive, p.surface, p.border),
        (&mut w.inactive, p.surface, p.border_strong),
        (&mut w.hovered, p.surface_hover, p.border_strong),
        (&mut w.active, p.row_hover, p.border_strong),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(size::BORDER, stroke);
        state.fg_stroke = Stroke::new(size::BORDER, p.text);
        state.corner_radius = control;
        state.expansion = 0.0;
    }
    // The scrollbar's thumb: the strong border color, fully round.
    w.inactive.bg_fill = p.border_strong;
    w.hovered.bg_fill = p.border_strong;
    w.active.bg_fill = p.border_strong;
    w.open = w.active;
    style.visuals = v;
    style
}

/// The terminal drawer's colors in one theme (`tokens.json`, "terminal").
#[derive(Clone, Copy, Debug)]
pub struct TerminalPalette {
    pub background: Color32,
    pub foreground: Color32,
    /// Text a program dims: the theme's faint text.
    pub dim: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    /// Find's matches, and the one shown.
    pub find: Color32,
    pub find_current: Color32,
    pub ansi: [Color32; 16],
}

pub fn terminal(dark: bool) -> TerminalPalette {
    let (k, t) = if dark {
        (kit::TERMINAL_DARK, kit::DARK)
    } else {
        (kit::TERMINAL_LIGHT, kit::LIGHT)
    };
    TerminalPalette {
        // On the light ground the terminal is a sheet, as every page is; the
        // kit's own is hardly told from the ground here.
        background: color(if dark { k.background } else { t.background }),
        foreground: color(k.foreground),
        dim: color(t.text_faint),
        cursor: color(k.cursor),
        selection: color(k.selection),
        find: color(k.find),
        find_current: color(k.find_current),
        ansi: k.ansi.map(color),
    }
}

/// A color by a terminal's number for it: the sixteen, then xterm's 6x6x6
/// cube and its 24 grays (16 to 255), which a program names exactly, then
/// the foreground (256), background (257) and cursor (258).
pub fn terminal_rgb(dark: bool, index: usize) -> Color32 {
    let t = terminal(dark);
    match index {
        0..16 => t.ansi[index],
        16..232 => {
            let i = index - 16;
            let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Color32::from_rgb(step(i / 36), step((i / 6) % 6), step(i % 6))
        }
        232..=255 => {
            let v = (8 + (index - 232) * 10) as u8;
            Color32::from_rgb(v, v, v)
        }
        257 => t.background,
        258 => t.cursor,
        _ => t.foreground,
    }
}
