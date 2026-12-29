//! A terminal on a computer of the fleet, for the phone: the desktop
//! app's tab (`pace_ssh::terminal`: the kept shell, reconnecting, the
//! terminal's state machine, keys and pastes) reached through the phone's
//! own resolver, and its screen handed to the app as lines of styled runs
//! to draw. The app draws, lays out and takes touches; everything a
//! terminal decides is here, so another app (Android) draws the same.

use crate::{ClientError, Device, failed, runtime};
use pace_brand as kit;
use pace_network::lock::Locked;
use pace_ssh::{
    place::{self, Pending, Place, Reached},
    terminal::{
        self, Grid, Mods, State,
        alacritty_terminal::{
            grid::{Dimensions, Scroll},
            index::{Column, Line, Point, Side},
            selection::{Selection, SelectionType},
            term::{TermMode, cell::Flags, viewport_to_point},
            vte::ansi::{Color as AnsiColor, CursorShape, NamedColor},
        },
    },
    words::{self, Ending, ending},
};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// Sets how many lines this device's terminals keep to scroll back
/// through (Settings), from 100 to 100,000. Open terminals follow at
/// [`TerminalSession::apply_settings`].
#[uniffi::export]
pub fn set_terminal_scrollback(lines: u32) {
    terminal::set_scrollback(lines as usize);
}

/// The lines a terminal keeps unless Settings says otherwise.
#[uniffi::export]
pub fn terminal_default_scrollback() -> u32 {
    terminal::SCROLLBACK as u32
}

/// What the app hears from a terminal or a computer's files. Called on
/// the library's threads, as often as output arrives: the app draws at
/// most once a frame.
#[uniffi::export(with_foreign)]
pub trait ScreenListener: Send + Sync {
    /// What it shows changed: read it again and draw.
    fn changed(&self);
}

/// A computer of the fleet, reached the way this phone reaches its
/// computers (`crate::ways`): the roster's address, looked up with the
/// phone's resolver, or where it says it is on the local network, on the
/// computer's SSH port.
pub(crate) struct PhonePlace {
    pub(crate) device: Arc<Device>,
    pub(crate) member: String,
    /// Where its stream is, `host:port`: the SSH port is beside it.
    address: String,
    ssh_port: u16,
    dark: AtomicBool,
    /// A program rang the bell since the app last asked.
    rang: AtomicBool,
    listener: Mutex<Option<Arc<dyn ScreenListener>>>,
}

impl PhonePlace {
    /// `member` from this device's host list, which must be a computer of
    /// its fleet: SSH trusts a computer's key only as the roster gives it.
    pub(crate) fn new(
        device: Arc<Device>,
        member: &str,
        ssh_port: u16,
    ) -> Result<Arc<Self>, ClientError> {
        let entry = device
            .host_entries()
            .into_iter()
            .find(|h| h.name == member)
            // A tab kept from another fleet, or for a computer since
            // removed: nothing here can reach it, so the tab offers Close.
            .ok_or_else(|| {
                let e = pace_ssh::words::not_in_fleet(member);
                ClientError::Unavailable {
                    title: e.title,
                    detail: e.detail,
                }
            })?;
        Ok(Arc::new(Self {
            device,
            member: member.to_owned(),
            address: entry.address,
            ssh_port: if ssh_port == 0 {
                pace_ssh::DEFAULT_PORT
            } else {
                ssh_port
            },
            dark: AtomicBool::new(false),
            rang: AtomicBool::new(false),
            listener: Mutex::new(None),
        }))
    }

    pub(crate) fn listen(&self, listener: Arc<dyn ScreenListener>) {
        *self.listener.locked() = Some(listener);
    }

    pub(crate) fn quiet(&self) {
        *self.listener.locked() = None;
    }

    async fn stream(&self) -> Result<tokio::net::TcpStream, (Ending, bool)> {
        let name = &self.member;
        let addr = crate::ways::find(
            &self.device.fleet_dir(),
            &self.device.identity(),
            name,
            &self.address,
            false,
        )
        .await
        .map_err(|why| (ending(format!("Couldn't find {name}"), why, true), true))?
        .addr;
        let addr = SocketAddr::new(addr.ip(), self.ssh_port);
        match tokio::time::timeout(
            Duration::from_secs(6),
            pace_network::tailnet::tcp_connect(addr),
        )
        .await
        {
            Ok(Ok(stream)) => Ok(stream),
            // "SSH is off" only where the computer said so at its last
            // check: a port that refuses one that said it is on is
            // something else.
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                let said = crate::last_seen::all(self.device.fleet_dir().path())
                    .remove(name)
                    .filter(|seen| seen.ssh_known)
                    .map(|seen| seen.ssh_port);
                Err((words::port_refused(name, said), true))
            }
            Ok(Err(e)) => Err((unreachable(name, &e.to_string()), true)),
            Err(_) => Err((unreachable(name, "no answer in 6 seconds"), true)),
        }
    }
}

fn unreachable(name: &str, why: &str) -> Ending {
    ending(
        format!("{name} isn't answering"),
        format!(
            "{name} didn't answer ({why}). Check that it's on, and that both are on Tailscale, or \
             on the same network with Local Network on there. Then try again."
        ),
        true,
    )
}

impl Place for PhonePlace {
    fn member(&self) -> &str {
        &self.member
    }

    fn reach(&self) -> Pending<'_, Result<Reached, (Ending, bool)>> {
        Box::pin(async move {
            let fleet = match self.device.fleet_dir().load() {
                Ok(Some(fleet)) => fleet,
                Ok(None) => {
                    return Err((
                        ending(
                            "This device is in no fleet",
                            "Join your fleet to open its computers' terminals and files.",
                            true,
                        ),
                        false,
                    ));
                }
                Err(e) => {
                    return Err((
                        ending(
                            "Couldn't read your fleet",
                            words::sentence(&e.to_string()),
                            true,
                        ),
                        false,
                    ));
                }
            };
            let stream = self.stream().await?;
            Ok(Reached {
                name: self.member.clone(),
                roster: fleet.roster,
                identity: (*self.device.identity()).clone(),
                stream,
            })
        })
    }

    fn changed(&self) {
        let listener = self.listener.locked().clone();
        if let Some(l) = listener {
            l.changed();
        }
    }

    fn color(&self, index: usize) -> [u8; 3] {
        palette(self.dark.load(Ordering::Relaxed)).indexed(index)
    }

    fn bell(&self) {
        self.rang.store(true, Ordering::Relaxed);
        self.changed();
    }

    fn roster_now(&self) -> Option<pace_network::fleet::Roster> {
        self.device
            .fleet_dir()
            .load()
            .ok()
            .flatten()
            .map(|f| f.roster)
    }
}

/// The terminal's colors from the brand kit, as bytes.
struct Palette {
    background: [u8; 3],
    foreground: [u8; 3],
    dim: [u8; 3],
    cursor: [u8; 3],
    selection: [u8; 3],
    ansi: [[u8; 3]; 16],
}

fn rgb(c: kit::Rgba) -> [u8; 3] {
    let [r, g, b, _] = c.rgba();
    [r, g, b]
}

fn palette(dark: bool) -> Palette {
    let (t, faint) = if dark {
        (kit::TERMINAL_DARK, kit::DARK.text_faint)
    } else {
        (kit::TERMINAL_LIGHT, kit::LIGHT.text_faint)
    };
    Palette {
        background: rgb(t.background),
        foreground: rgb(t.foreground),
        dim: rgb(faint),
        cursor: rgb(t.cursor),
        selection: rgb(t.selection),
        ansi: t.ansi.map(rgb),
    }
}

impl Palette {
    /// A color by a terminal's number for it: the sixteen, xterm's cube
    /// and grays, then foreground (256), background (257), cursor (258).
    fn indexed(&self, index: usize) -> [u8; 3] {
        match index {
            0..16 => self.ansi[index],
            16..232 => {
                let i = index - 16;
                let step = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                [step(i / 36), step((i / 6) % 6), step(i % 6)]
            }
            232..=255 => {
                let v = (8 + (index - 232) * 10) as u8;
                [v, v, v]
            }
            257 => self.background,
            258 => self.cursor,
            _ => self.foreground,
        }
    }

    fn resolve(
        &self,
        c: AnsiColor,
        colors: &terminal::alacritty_terminal::term::color::Colors,
    ) -> [u8; 3] {
        let own = |r: terminal::alacritty_terminal::vte::ansi::Rgb| [r.r, r.g, r.b];
        match c {
            AnsiColor::Spec(r) => own(r),
            AnsiColor::Indexed(i) => colors[i as usize]
                .map(own)
                .unwrap_or_else(|| self.indexed(i as usize)),
            AnsiColor::Named(n) => {
                if let Some(r) = colors[n] {
                    return own(r);
                }
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
                    NamedColor::Background => self.background,
                    NamedColor::Cursor => self.cursor,
                    NamedColor::DimForeground => self.dim,
                    n if (n as usize) < 16 => self.ansi[n as usize],
                    // A dimmed color stays its color: the kit has no dim
                    // steps, and faint is for the default text.
                    n => self.ansi[(n as usize - NamedColor::DimBlack as usize).min(7)],
                }
            }
        }
    }

    /// Text closer than 3:1 to its background takes the terminal's text
    /// or ground color, whichever reads (the kit's floor).
    fn readable(&self, fg: [u8; 3], bg: [u8; 3]) -> [u8; 3] {
        if contrast(fg, bg) >= 3.0 {
            return fg;
        }
        if contrast(self.foreground, bg) >= contrast(self.background, bg) {
            self.foreground
        } else {
            self.background
        }
    }
}

fn luminance(c: [u8; 3]) -> f32 {
    let lin = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn packed(c: [u8; 3]) -> u32 {
    (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32
}

/// Where a terminal is, for the app's banner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerminalPhase {
    /// Reaching the computer, before the shell has answered.
    Connecting,
    /// The shell is attached and answering.
    Live,
    /// The connection dropped; it attaches again by itself.
    Reconnecting,
    /// Over: Reconnect starts a new shell (or, when `gone`, Start a New
    /// Shell).
    Ended,
}

/// A terminal's state in words.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerminalStatus {
    /// Where it is.
    pub phase: TerminalPhase,
    /// "Reconnecting to studio…", "SSH is off on studio"; empty while
    /// live or connecting.
    pub title: String,
    /// What happened and what to do.
    pub detail: String,
    /// Since when, on the kit's 24-hour clock.
    pub since: String,
    /// Failed (a red lamp) rather than ended by the shell or the person.
    pub failed: bool,
    /// The kept shell is gone: the way on is a new shell.
    pub gone: bool,
    /// The computer was taken out of the fleet, or was never in it: nothing
    /// here can reach it until it is added, so the tab offers Close.
    pub removed: bool,
    /// Nothing answered on the SSH port: SSH is off there.
    pub ssh_off: bool,
    /// The banner's button (`Ending::action`); empty while connecting.
    pub action: String,
}

/// The cursor's shape, as the program asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CursorKind {
    /// A filled cell.
    Block,
    /// A line under the cell.
    Underline,
    /// A line at the cell's left edge.
    Bar,
    /// The program hid it.
    Hidden,
}

/// Cells of one background color on a line.
#[derive(Debug, Clone, uniffi::Record)]
pub struct CellSpan {
    /// The first cell's column, from 0.
    pub col: u16,
    /// How many cells.
    pub cells: u16,
    /// 0xRRGGBB.
    pub color: u32,
}

/// Text in one style on a line. A run of ASCII is drawn as one string,
/// each character one cell; anything else is a run of one character,
/// drawn in its cell (two for a wide one).
#[derive(Debug, Clone, uniffi::Record)]
pub struct TextRun {
    /// The first cell's column, from 0.
    pub col: u16,
    /// How many cells it covers.
    pub cells: u16,
    /// The characters.
    pub text: String,
    /// Their color, 0xRRGGBB.
    pub color: u32,
    /// Drawn bold.
    pub bold: bool,
    /// Drawn underlined.
    pub underline: bool,
    /// Drawn struck through.
    pub strike: bool,
    /// A line, block or Powerline character the app draws as a shape
    /// filling its cell, so neighbors join ([`TextRun::arms`] for a
    /// line).
    pub shape: bool,
    /// For a line-drawing character: its arms (left, right, up, down; 1
    /// light, 2 heavy, 3 double) and dashes, from `pace_ssh::terminal::box_arms`.
    pub arms: Vec<u8>,
}

/// One line of a terminal, ready to draw: backgrounds first, then text.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerminalLine {
    /// Its cells whose background is not the terminal's own.
    pub backgrounds: Vec<CellSpan>,
    /// Its text, left to right.
    pub runs: Vec<TextRun>,
}

/// What a terminal shows now, ready to draw: the visible lines (the
/// scrollback's when scrolled back), the cursor, and the colors.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerminalGrid {
    /// How many columns wide it is.
    pub cols: u16,
    /// How many rows tall it is.
    pub rows: u16,
    /// The visible lines, top to bottom.
    pub lines: Vec<TerminalLine>,
    /// The cursor's cell on the screen, or -1 when it is not in view.
    pub cursor_row: i32,
    /// The cursor's column, as `cursor_row`.
    pub cursor_col: i32,
    /// The cursor's shape.
    pub cursor: CursorKind,
    /// The cursor's color, 0xRRGGBB.
    pub cursor_color: u32,
    /// Lines scrolled back from the bottom, and how many there are.
    pub scrolled: u32,
    /// How many lines of scrollback there are.
    pub history: u32,
    /// The terminal's background, 0xRRGGBB.
    pub background: u32,
    /// The color of plain text, 0xRRGGBB.
    pub foreground: u32,
    /// The program reads the mouse: a tap goes to it as a click.
    pub mouse: bool,
    /// A full-screen program (vim, htop) is on the alternate screen.
    pub alternate: bool,
    /// Something is selected.
    pub selecting: bool,
}

/// How a touch selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SelectBy {
    /// Character by character.
    Character,
    /// Whole words.
    Word,
    /// Whole lines.
    Line,
}

/// One terminal: a kept shell on a computer, attached.
#[derive(uniffi::Object)]
pub struct TerminalSession {
    place: Arc<PhonePlace>,
    inner: Mutex<terminal::Session>,
    /// The modifiers the key row or a hardware keyboard holds down.
    mods: Mutex<Mods>,
    /// Find, while it is open: the matches and the one shown.
    find: Mutex<Option<Finding>>,
}

/// The most matches Find marks and counts, as on the desktop.
const FIND_MAX: usize = 999;

/// What Find holds while it is open.
struct Finding {
    matches: Vec<terminal::alacritty_terminal::term::search::Match>,
    current: usize,
    more: bool,
    /// Something was sought: no match then says so.
    sought: bool,
}

/// Where Find is, for its bar.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FindState {
    /// How many matches, up to 999.
    pub count: u32,
    /// There were more than `count`.
    pub more: bool,
    /// Which is shown, from 1; 0 when there are none.
    pub at: u32,
    /// All of that as the bar says it: "2 of 14", "No Matches".
    pub words: String,
}

/// Another device's size is the one a kept shell has now.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SizeTaken {
    pub by: String,
    pub cols: u16,
    pub rows: u16,
    /// The notice's title, and the notice whole.
    pub title: String,
    pub words: String,
}

#[uniffi::export]
impl Device {
    /// Opens a terminal on `member` (a computer of this device's fleet)
    /// at `ssh_port` (0 for the default, 47601): a new kept shell, or,
    /// given `attach`, the kept shell of that name; a new one starts in
    /// the folder `dir` when given (Open Terminal Here). `cols` and `rows` are
    /// the size laid out now, `cell_w` and `cell_h` a cell's pixels.
    /// Returns at once; `listener` hears every change, starting with
    /// Connecting.
    #[allow(clippy::too_many_arguments)]
    pub fn open_terminal(
        self: Arc<Self>,
        member: String,
        ssh_port: u16,
        attach: Option<String>,
        dir: Option<String>,
        cols: u16,
        rows: u16,
        cell_w: u16,
        cell_h: u16,
        dark: bool,
        listener: Arc<dyn ScreenListener>,
    ) -> Result<Arc<TerminalSession>, ClientError> {
        self.opened_now(&member);
        let place = PhonePlace::new(self, &member, ssh_port)?;
        place.dark.store(dark, Ordering::Relaxed);
        place.listen(listener);
        let grid = Grid {
            cols: cols.max(2),
            rows: rows.max(1),
            cell_w,
            cell_h,
        };
        let inner = terminal::Session::start(place.clone(), runtime().handle(), grid, attach, dir);
        Ok(Arc::new(TerminalSession {
            place,
            inner: Mutex::new(inner),
            mods: Mutex::new(Mods::default()),
            find: Mutex::new(None),
        }))
    }
}

/// The key a USB HID usage (the keyboard page) is, on a US layout.
fn key_of(usage: u16, shift: bool) -> Option<terminal::Key> {
    use terminal::Key as K;
    let letter = |c: u8| K::Char((if shift { c.to_ascii_uppercase() } else { c }) as char);
    Some(match usage {
        0x04..=0x1D => letter(b'a' + (usage - 0x04) as u8),
        0x1E..=0x27 => {
            let plain = b"1234567890"[(usage - 0x1E) as usize];
            let shifted = b"!@#$%^&*()"[(usage - 0x1E) as usize];
            K::Char((if shift { shifted } else { plain }) as char)
        }
        0x28 => K::Enter,
        0x29 => K::Escape,
        0x2A => K::Backspace,
        0x2B => K::Tab,
        0x2C => K::Char(' '),
        0x2D..=0x38 => {
            let i = (usage - 0x2D) as usize;
            // 0x32 is the non-US hash key; a US keyboard has none.
            let plain = b"-=[]\\#;'`,./"[i];
            let shifted = b"_+{}|~:\"~<>?"[i];
            K::Char((if shift { shifted } else { plain }) as char)
        }
        0x3A..=0x45 => K::F((usage - 0x3A + 1) as u8),
        0x49 => K::Insert,
        0x4A => K::Home,
        0x4B => K::PageUp,
        0x4C => K::Delete,
        0x4D => K::End,
        0x4E => K::PageDown,
        0x4F => K::Right,
        0x50 => K::Left,
        0x51 => K::Down,
        0x52 => K::Up,
        _ => return None,
    })
}

impl TerminalSession {
    fn mode(&self) -> TermMode {
        *self.inner.locked().term.lock().mode()
    }

    /// Sends bytes the person typed: the view goes back to the bottom and
    /// what was selected is let go, as a terminal does.
    fn typed(&self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        let inner = self.inner.locked();
        {
            let mut term = inner.term.lock();
            term.scroll_display(Scroll::Bottom);
            term.selection = None;
        }
        inner.send(bytes);
        drop(inner);
        self.place.changed();
    }

    /// A key with the modifiers held, sent.
    fn press_key(&self, key: terminal::Key, m: Mods) {
        let mode = self.mode();
        let bytes = match key {
            terminal::Key::Char(c) if !m.ctrl && !m.alt => c.to_string().into_bytes(),
            key => match terminal::key_bytes(key, m, mode, true) {
                Some(b) => b,
                None => return,
            },
        };
        self.typed(bytes);
    }

    fn cell_point(&self, col: u16, row: u16) -> Point {
        let inner = self.inner.locked();
        let term = inner.term.lock();
        let offset = term.grid().display_offset();
        let col = (col as usize).min(term.columns().saturating_sub(1));
        let row = (row as usize).min(term.screen_lines().saturating_sub(1));
        viewport_to_point(offset, Point::new(row, Column(col)))
    }
}

#[uniffi::export]
impl TerminalSession {
    /// The computer's name in the fleet.
    pub fn member(&self) -> String {
        self.place.member.clone()
    }

    /// The kept shell's name, once the computer keeps it: what Running Terminals
    /// lists, and what the app remembers to attach to again.
    pub fn kept_name(&self) -> Option<String> {
        self.inner.locked().kept_name()
    }

    /// Where the terminal is, for the app's banner.
    pub fn status(&self) -> TerminalStatus {
        let state = self.inner.locked().state();
        let (phase, e) = match state {
            State::Connecting => (TerminalPhase::Connecting, None),
            State::Live => (TerminalPhase::Live, None),
            State::Reconnecting(e) => (TerminalPhase::Reconnecting, Some(e)),
            State::Ended(e) => (TerminalPhase::Ended, Some(e)),
        };
        let e = e.unwrap_or_else(|| ending("", "", false));
        let action = match phase {
            TerminalPhase::Connecting | TerminalPhase::Live => "",
            _ => e.action(phase == TerminalPhase::Reconnecting),
        };
        TerminalStatus {
            phase,
            action: action.into(),
            title: match phase {
                TerminalPhase::Connecting => format!("Connecting to {}…", self.place.member),
                _ => e.title,
            },
            detail: e.detail,
            since: e.at,
            failed: e.failed,
            gone: e.gone,
            removed: e.removed,
            ssh_off: e.port_closed,
        }
    }

    /// The screen as it is now, ready to draw.
    pub fn screen(&self) -> TerminalGrid {
        let dark = self.place.dark.load(Ordering::Relaxed);
        let p = palette(dark);
        let inner = self.inner.locked();
        let live = matches!(inner.state(), State::Live);
        let term = inner.term.lock();
        let cols = term.columns() as u16;
        let rows = term.screen_lines() as u16;
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let selection = content.selection;
        let cursor = content.cursor;
        let colors = content.colors;
        let mode = content.mode;
        let finding = self.find.locked();
        // Only the matches in view, so a long list costs a draw nothing.
        let marks: Vec<_> = finding
            .iter()
            .flat_map(|f| {
                f.matches.iter().enumerate().filter_map(|(i, m)| {
                    (m.end().line.0 + offset >= 0 && m.start().line.0 + offset < rows as i32)
                        .then_some((m, i == f.current))
                })
            })
            .collect();
        let mut lines: Vec<TerminalLine> = (0..rows)
            .map(|_| TerminalLine {
                backgrounds: Vec::new(),
                runs: Vec::new(),
            })
            .collect();
        for item in content.display_iter {
            let line = item.point.line.0 + offset;
            if line < 0 || line >= rows as i32 {
                continue;
            }
            let col = item.point.column.0 as u16;
            let c = item.cell;
            let flags = c.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = p.resolve(c.fg, colors);
            let mut bg = p.resolve(c.bg, colors);
            if flags.contains(Flags::DIM)
                && matches!(c.fg, AnsiColor::Named(NamedColor::Foreground))
            {
                fg = p.dim;
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if selection.is_some_and(|s| s.contains(item.point)) {
                bg = p.selection;
            }
            // The match shown in the cursor's color, the rest as a
            // selection is.
            if let Some((_, current)) = marks.iter().find(|(m, _)| m.contains(&item.point)) {
                if *current {
                    bg = p.cursor;
                    fg = p.background;
                } else {
                    bg = p.selection;
                }
            }
            let shape = terminal::is_shape(c.c);
            if (fg != p.foreground || bg != p.background) && fg != bg && !shape {
                fg = p.readable(fg, bg);
            }
            if flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let width: u16 = if flags.contains(Flags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let out = &mut lines[line as usize];
            if bg != p.background {
                match out.backgrounds.last_mut() {
                    Some(s) if s.col + s.cells == col && s.color == packed(bg) => s.cells += width,
                    _ => out.backgrounds.push(CellSpan {
                        col,
                        cells: width,
                        color: packed(bg),
                    }),
                }
            }
            let ch = c.c;
            let underline = flags.intersects(Flags::ALL_UNDERLINES);
            let strike = flags.contains(Flags::STRIKEOUT);
            if (ch == ' ' || ch == '\0') && !underline && !strike {
                continue;
            }
            let ch = if ch == '\0' { ' ' } else { ch };
            let bold = flags.contains(Flags::BOLD);
            let color = packed(fg);
            if ch.is_ascii()
                && width == 1
                && let Some(r) = out.runs.last_mut()
                && !r.shape
                && r.col + r.cells == col
                && r.color == color
                && r.bold == bold
                && r.underline == underline
                && r.strike == strike
                && r.text.is_ascii()
            {
                r.text.push(ch);
                r.cells += 1;
                continue;
            }
            let arms = terminal::box_arms(ch as u32)
                .map(|(a, d)| vec![a[0], a[1], a[2], a[3], d])
                .unwrap_or_default();
            out.runs.push(TextRun {
                col,
                cells: width,
                text: ch.to_string(),
                color,
                bold,
                underline,
                strike,
                shape,
                arms,
            });
        }
        let cursor_line = cursor.point.line.0 + offset;
        let shown =
            live && cursor.shape != CursorShape::Hidden && (0..rows as i32).contains(&cursor_line);
        TerminalGrid {
            cols,
            rows,
            lines,
            cursor_row: if shown { cursor_line } else { -1 },
            cursor_col: if shown {
                cursor.point.column.0 as i32
            } else {
                -1
            },
            cursor: match cursor.shape {
                CursorShape::Underline => CursorKind::Underline,
                CursorShape::Beam => CursorKind::Bar,
                CursorShape::Hidden => CursorKind::Hidden,
                _ => CursorKind::Block,
            },
            cursor_color: packed(p.cursor),
            scrolled: offset as u32,
            history: term.grid().history_size() as u32,
            background: packed(p.background),
            foreground: packed(p.foreground),
            mouse: mode.intersects(TermMode::MOUSE_MODE),
            alternate: mode.contains(TermMode::ALT_SCREEN),
            selecting: selection.is_some(),
        }
    }

    /// The size laid out: the grid reflows, and the computer's shell is
    /// told.
    pub fn resize(&self, cols: u16, rows: u16, cell_w: u16, cell_h: u16) {
        let grid = Grid {
            cols: cols.max(2),
            rows: rows.max(1),
            cell_w,
            cell_h,
        };
        self.inner.locked().resize(grid);
        self.place.changed();
    }

    /// Light or dark: the colors drawn, and what a program asking for one
    /// is told.
    pub fn set_dark(&self, dark: bool) {
        self.place.dark.store(dark, Ordering::Relaxed);
        self.place.changed();
    }

    /// Text typed: with Ctrl held (the key row's), a control character;
    /// with Alt, ESC before it; a new line is Enter.
    pub fn text(&self, text: String) {
        let m = *self.mods.locked();
        let mut out = Vec::new();
        for c in text.chars() {
            let c = if c == '\n' { '\r' } else { c };
            if (m.ctrl || m.alt)
                && c != '\r'
                && let Some(b) = terminal::key_bytes(terminal::Key::Char(c), m, self.mode(), true)
            {
                out.extend(b);
                continue;
            }
            let mut buf = [0; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
        self.typed(out);
    }

    /// A key pressed and released (USB HID usage), with whatever
    /// modifiers are down.
    pub fn tap_key(&self, usage: u16) {
        let m = *self.mods.locked();
        if let Some(key) = key_of(usage, m.shift) {
            self.press_key(key, m);
        }
    }

    /// A key down or up. The modifiers are held for the keys that follow;
    /// any other key is sent as it goes down.
    pub fn key(&self, usage: u16, down: bool) {
        {
            let mut m = self.mods.locked();
            match usage {
                0xE0 | 0xE4 => return m.ctrl = down,
                0xE1 | 0xE5 => return m.shift = down,
                0xE2 | 0xE6 => return m.alt = down,
                // Cmd (the key row's ⌘): nothing a shell reads.
                0xE3 | 0xE7 => return,
                _ => {}
            }
        }
        if down {
            self.tap_key(usage);
        }
    }

    /// A hardware keyboard's key going down: `characters` is what it
    /// types with the modifiers (the keyboard's own layout),
    /// `unmodified` what it types without them. Cmd's keys are the
    /// app's, never sent.
    pub fn press(
        &self,
        usage: u16,
        characters: String,
        unmodified: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
    ) {
        let m = Mods { shift, alt, ctrl };
        match key_of(usage, shift) {
            Some(terminal::Key::Char(_)) | None => {}
            Some(key) => return self.press_key(key, m),
        }
        if ctrl {
            if let Some(c) = unmodified.chars().next() {
                self.press_key(terminal::Key::Char(c.to_ascii_lowercase()), m);
            }
        } else if !characters.is_empty() {
            self.typed(characters.replace('\n', "\r").into_bytes());
        }
    }

    /// Pastes text: bracketed when the program asked, and only what can
    /// be typed (no escape or other control character), so text on the
    /// clipboard cannot press keys of its own.
    pub fn paste(&self, text: String) {
        let mut out = Vec::new();
        terminal::paste(&mut out, &text, self.mode());
        self.typed(out);
    }

    /// Scrolls by `lines` (positive: back into the scrollback). A
    /// full-screen program gets the wheel instead: as mouse reports when
    /// it reads the mouse, else as arrow keys.
    pub fn scroll(&self, lines: i32) {
        if lines == 0 {
            return;
        }
        let mode = self.mode();
        if mode.intersects(TermMode::MOUSE_MODE) {
            let mut out = Vec::new();
            let button = if lines > 0 { 64 } else { 65 };
            for _ in 0..lines.unsigned_abs().min(50) {
                terminal::mouse_report(&mut out, mode, button, 0, 0, true, Mods::default());
            }
            self.inner.locked().send(out);
            return;
        }
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let key = if lines > 0 {
                terminal::Key::Up
            } else {
                terminal::Key::Down
            };
            let mut out = Vec::new();
            for _ in 0..lines.unsigned_abs().min(50) {
                out.extend(
                    terminal::key_bytes(key, Mods::default(), mode, true).unwrap_or_default(),
                );
            }
            self.inner.locked().send(out);
            return;
        }
        let inner = self.inner.locked();
        inner.term.lock().scroll_display(Scroll::Delta(lines));
        drop(inner);
        self.place.changed();
    }

    /// A tap at a cell, for a program that reads the mouse: a click
    /// there. Nothing for one that does not.
    pub fn click(&self, col: u16, row: u16) {
        let mode = self.mode();
        if !mode.intersects(TermMode::MOUSE_MODE) {
            return;
        }
        let mut out = Vec::new();
        let (c, r) = (col as usize, row as usize);
        terminal::mouse_report(&mut out, mode, 0, c, r, true, Mods::default());
        terminal::mouse_report(&mut out, mode, 0, c, r, false, Mods::default());
        self.inner.locked().send(out);
    }

    /// Starts a selection at a cell of the screen.
    pub fn select_at(&self, col: u16, row: u16, by: SelectBy) {
        let point = self.cell_point(col, row);
        let kind = match by {
            SelectBy::Character => SelectionType::Simple,
            SelectBy::Word => SelectionType::Semantic,
            SelectBy::Line => SelectionType::Lines,
        };
        let inner = self.inner.locked();
        let mut term = inner.term.lock();
        let mut s = Selection::new(kind, point, Side::Left);
        s.update(point, Side::Right);
        term.selection = Some(s);
        drop(term);
        drop(inner);
        self.place.changed();
    }

    /// Moves the selection's moving end to a cell.
    pub fn select_to(&self, col: u16, row: u16) {
        let point = self.cell_point(col, row);
        let inner = self.inner.locked();
        let mut term = inner.term.lock();
        if let Some(s) = term.selection.as_mut() {
            s.update(point, Side::Right);
        }
        drop(term);
        drop(inner);
        self.place.changed();
    }

    /// Selects the whole scrollback and screen.
    pub fn select_all(&self) {
        let inner = self.inner.locked();
        let mut term = inner.term.lock();
        let top = Point::new(Line(-(term.grid().history_size() as i32)), Column(0));
        let bottom = Point::new(
            Line(term.screen_lines() as i32 - 1),
            Column(term.columns().saturating_sub(1)),
        );
        let mut s = Selection::new(SelectionType::Simple, top, Side::Left);
        s.update(bottom, Side::Right);
        term.selection = Some(s);
        drop(term);
        drop(inner);
        self.place.changed();
    }

    /// Selects nothing.
    pub fn clear_selection(&self) {
        self.inner.locked().term.lock().selection = None;
        self.place.changed();
    }

    /// The selected text, to copy.
    pub fn selected_text(&self) -> Option<String> {
        self.inner
            .locked()
            .term
            .lock()
            .selection_to_string()
            .filter(|t| !t.is_empty())
    }

    /// Find: every place `query` appears in the scrollback and on the
    /// screen; the newest is shown and scrolled to.
    pub fn find(&self, query: String) -> FindState {
        let inner = self.inner.locked();
        let mut term = inner.term.lock();
        let (matches, more) = terminal::find_all(&term, &query, FIND_MAX);
        let current = matches.len().saturating_sub(1);
        if let Some(m) = matches.get(current) {
            term.scroll_to_point(*m.start());
        }
        drop(term);
        drop(inner);
        let at = if matches.is_empty() { 0 } else { current + 1 };
        let state = FindState {
            count: matches.len() as u32,
            more,
            at: at as u32,
            words: pace_ssh::words::find_count(&query, at, matches.len(), more),
        };
        *self.find.locked() = Some(Finding {
            matches,
            current,
            more,
            sought: !query.is_empty(),
        });
        self.place.changed();
        state
    }

    /// The next match (or the one before), going round.
    pub fn find_step(&self, forward: bool) -> FindState {
        let mut find = self.find.locked();
        let Some(found) = find.as_mut().filter(|f| !f.matches.is_empty()) else {
            let sought = find.as_ref().is_some_and(|f| f.sought);
            return FindState {
                count: 0,
                more: false,
                at: 0,
                words: pace_ssh::words::find_count(if sought { "?" } else { "" }, 0, 0, false),
            };
        };
        let n = found.matches.len() as i64;
        let step = if forward { 1 } else { -1 };
        found.current = (found.current as i64 + step).rem_euclid(n) as usize;
        let at = *found.matches[found.current].start();
        let state = FindState {
            count: n as u32,
            more: found.more,
            at: found.current as u32 + 1,
            words: pace_ssh::words::find_count("?", found.current + 1, n as usize, found.more),
        };
        drop(find);
        self.inner.locked().term.lock().scroll_to_point(at);
        self.place.changed();
        state
    }

    /// Closes Find: its marks go.
    pub fn find_close(&self) {
        *self.find.locked() = None;
        self.place.changed();
    }

    /// Whose size the kept shell has, when it is another device's.
    pub fn size_taken(&self) -> Option<SizeTaken> {
        let taken = self.inner.locked().size_taken()?;
        Some(SizeTaken {
            title: taken.title(),
            words: taken.words(),
            by: taken.by,
            cols: taken.cols,
            rows: taken.rows,
        })
    }

    /// Use This Size: the shell takes this device's size again.
    pub fn take_size(&self) {
        self.inner.locked().take_size();
    }

    /// Whether a program rang the bell since this was last asked.
    pub fn take_bell(&self) -> bool {
        self.place.rang.swap(false, Ordering::Relaxed)
    }

    /// Follows what Settings changed (the scrollback).
    pub fn apply_settings(&self) {
        self.inner.locked().apply_settings();
    }

    /// Calls this tab's kept shell by `name` from now on (tidied to what
    /// a host takes, returned). Blocks; call it off the main thread.
    pub fn rename(&self, name: String) -> Result<String, ClientError> {
        let new = pace_ssh::kept::tidy_name(&name).ok_or_else(|| {
            failed("Use letters, digits, '.', '-' or '_' for a running terminal's name.".to_owned())
        })?;
        let old = self
            .kept_name()
            .ok_or_else(|| failed("This shell has no name to change yet.".to_owned()))?;
        if old != new {
            runtime()
                .block_on(place::rename_kept(&*self.place, &old, &new))
                .map_err(failed)?;
            self.inner.locked().set_kept_name(&new);
        }
        Ok(new)
    }

    /// The name a person gave this shell, if one did: a tab's own name
    /// (`tab-1a2b3c`) says nothing.
    pub fn given_name(&self) -> Option<String> {
        self.kept_name()
            .filter(|n| pace_ssh::kept::is_given_name(n))
    }

    /// Reconnect Now, Reconnect or Start a New Shell: attaches again, or
    /// starts a new shell under what the screen showed.
    pub fn retry(&self) {
        self.inner.locked().reconnect();
    }

    /// The app came back from the background, or the network changed:
    /// the connection is most likely gone, so attach again at once.
    pub fn resumed(&self, why: String) {
        self.inner.locked().reattach(why);
    }

    /// Lets the shell go: it keeps running on the computer.
    pub fn close(&self) {
        self.place.quiet();
        self.inner.locked().close();
    }

    /// Ends the kept shell on the computer, then lets go. Blocks; call it
    /// off the main thread.
    pub fn end_shell(&self) -> Result<(), ClientError> {
        let name = self.kept_name();
        self.close();
        if let Some(name) = name {
            runtime()
                .block_on(place::kept_request(&*self.place, &format!("end {name}")))
                .map_err(failed)?;
        }
        Ok(())
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.place.quiet();
    }
}

/// One kept shell on a computer, as Running Terminals lists it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct KeptShell {
    /// Its name on the computer.
    pub name: String,
    /// The device that opened it, by its name in the fleet.
    pub opened_by: String,
    /// When, in Unix seconds.
    pub opened: u64,
    /// Devices attached now.
    pub attached: u32,
    /// When it ends unless a device attaches first, in Unix seconds.
    pub ends: Option<u64>,
    /// What it is running, in the words its owner knows it by: the line
    /// they entered at its prompt (`while true; do make; sleep 60; done`)
    /// where the computer read it, else the program's own command line;
    /// none while it is at its prompt.
    pub running: Option<String>,
    /// Its folder, where the computer says (Linux).
    pub folder: Option<String>,
    /// What a person calls it (`labels::kept_title`).
    pub title: String,
    /// What runs in it: "Running `make`", "At its prompt".
    pub doing: String,
    /// Who opened it and when, and who is attached or when it ends.
    pub detail: String,
    /// The question before ending it, and the line under that.
    pub end_title: String,
    pub end_detail: String,
}

/// A computer's kept shells.
#[derive(Debug, Clone, uniffi::Record)]
pub struct KeptShells {
    /// The kept shells, as the computer lists them.
    pub shells: Vec<KeptShell>,
    /// At most this many at once; 0 when kept shells are off there.
    pub max: u32,
    /// An unattached shell ends after this many hours.
    pub hours: u64,
    /// Both of those in a sentence; empty while kept shells are off.
    pub limits: String,
}

#[uniffi::export]
impl Device {
    /// The kept shells on `member`. Blocks; call it off the main thread.
    pub fn kept_shells(
        self: Arc<Self>,
        member: String,
        ssh_port: u16,
    ) -> Result<KeptShells, ClientError> {
        // Who opened each, as people named that device.
        let fleet = self.fleet_dir().load().ok().flatten();
        let place = PhonePlace::new(self, &member, ssh_port)?;
        let answer = runtime()
            .block_on(place::kept_request(&*place, "list"))
            .map_err(failed)?;
        if answer.status != 0 {
            return Err(failed(words::sentence(&answer.message)));
        }
        let reply: pace_ssh::kept::ListReply =
            serde_json::from_slice(&answer.output).map_err(|e| {
                failed(format!(
                    "{member} answered with a list this app can't read: {e}"
                ))
            })?;
        let shown = |name: &str| {
            fleet
                .as_ref()
                .and_then(|f| f.roster.member(name))
                .map_or(name, |m| m.shown())
                .to_owned()
        };
        Ok(crate::labels::kept_list(reply, &shown(&member), shown))
    }

    /// Ends the kept shell `name` on `member`. Blocks.
    pub fn end_kept_shell(
        self: Arc<Self>,
        member: String,
        ssh_port: u16,
        name: String,
    ) -> Result<(), ClientError> {
        let place = PhonePlace::new(self, &member, ssh_port)?;
        let answer = runtime()
            .block_on(place::kept_request(&*place, &format!("end {name}")))
            .map_err(failed)?;
        if answer.status != 0 {
            return Err(failed(words::sentence(&answer.message)));
        }
        Ok(())
    }
}
