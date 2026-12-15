//! A kept shell's screen, held on the host while no one may be watching,
//! so a device that attaches gets it back: its scrollback, its main
//! screen, the alternate screen a full-screen program draws on, the
//! cursor and the input modes the program asked for.
//!
//! `vt100` keeps the screen. Two things it does not give back are kept
//! here: the scrollback, as one line of text with its colors per line the
//! program wrote (far smaller than cells, and whole, so a device of another
//! width wraps it at its own), and the main screen as it was when a program
//! switched to the alternate one (`vt100` shows only the screen in use).
//!
//! A shell may also say where its prompt and its command are (OSC 133, the
//! marks fish and a configured bash or zsh print), and where it is (OSC 7,
//! or OSC 9;9 from a Windows shell): [`Mirror::take_entered`] and
//! [`Mirror::folder`].

use std::collections::VecDeque;
use vt100::capture::{BasicFormattedCaptureState, RowContents};

/// The longest line the scrollback keeps whole, in bytes of text and
/// colors; a longer one goes on as a new line.
const LINE_MAX: usize = 64 << 10;

/// Answers whether a row just written ran on into the next: what
/// `write_formatted_basic` would start the next row with.
struct FirstChar(Option<char>);

impl std::fmt::Write for FirstChar {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0 = s.chars().next();
        Err(std::fmt::Error)
    }
}

/// The rows that scroll off the top of the main screen, newest last, one
/// entry to a line the program wrote however many rows it wrapped over.
struct History {
    lines: VecDeque<String>,
    limit: usize,
    /// The last row kept ran on into the next.
    open: bool,
    /// How many rows have scrolled off the main screen, ever.
    scrolled: u64,
    /// The shell marked where what is typed begins (OSC 133;B).
    input: Option<Mark>,
    /// The shell's marks have been seen: it says itself what it runs.
    marked: bool,
    /// The line the shell last said it runs (OSC 133;C), to be taken.
    entered: Option<String>,
    /// The folder the shell last said it is in.
    folder: Option<String>,
    /// The longest title the parser handed over whole: what it had kept
    /// in memory to do so.
    #[cfg(test)]
    longest_title: usize,
}

impl vt100::Callbacks for History {
    #[cfg(test)]
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.longest_title = self.longest_title.max(title.len());
    }

    fn unhandled_osc(&mut self, screen: &mut vt100::Screen, params: &[&[u8]]) {
        match params {
            [b"133", kind, ..] => match kind.first() {
                Some(b'B') => {
                    self.marked = true;
                    self.input = Some(mark_of(screen, self.scrolled));
                }
                Some(b'C') => {
                    self.marked = true;
                    if let Some(mark) = self.input.take() {
                        let (row, col) = screen.cursor_position();
                        // The shell moved to the next line for the output,
                        // or has not yet.
                        let row = if col == 0 { row.saturating_sub(1) } else { row };
                        self.entered = text_from(screen, self.scrolled, mark, row);
                    }
                }
                Some(b'A' | b'D') => {
                    self.marked = true;
                    self.input = None;
                }
                _ => {}
            },
            [b"7", url, ..] => self.folder = folder_of_url(url).or(self.folder.take()),
            [b"9", b"9", path, ..] => {
                if let Ok(path) = std::str::from_utf8(path)
                    && !path.is_empty()
                {
                    self.folder = Some(path.trim_matches('"').to_owned());
                }
            }
            _ => {}
        }
    }

    fn on_scroll(&mut self, row: RowContents<'_>, is_alternate: bool) {
        // The alternate screen keeps no scrollback, as in a terminal.
        if is_alternate {
            return;
        }
        self.scrolled += 1;
        if self.limit == 0 {
            return;
        }
        let mut line = String::new();
        let mut state = BasicFormattedCaptureState::new();
        let _ = row.write_formatted_basic(&mut line, &mut state);
        let mut next = FirstChar(None);
        let _ = row.write_formatted_basic(&mut next, &mut state);
        let wraps = next.0 != Some('\n');
        match self.lines.back_mut() {
            Some(last) if self.open && last.len() + line.len() <= LINE_MAX => {
                last.push_str("\x1b[m");
                last.push_str(&line);
            }
            _ => {
                if self.lines.len() >= self.limit {
                    self.lines.pop_front();
                }
                self.lines.push_back(line);
            }
        }
        self.open = wraps;
    }
}

/// The cursor's place on `screen`.
fn mark_of(screen: &vt100::Screen, scrolled: u64) -> Mark {
    let (row, col) = screen.cursor_position();
    Mark { row, col, scrolled }
}

/// The text from `mark` to the end of the row `end` (where the mark now
/// is, after what has scrolled), without a right-hand prompt on its last
/// row. `None` when the mark's row has scrolled away.
fn text_from(screen: &vt100::Screen, scrolled: u64, mark: Mark, end: u16) -> Option<String> {
    if screen.alternate_screen() {
        return None;
    }
    let (rows, cols) = screen.size();
    let gone = scrolled.checked_sub(mark.scrolled)?;
    let start = u64::from(mark.row).checked_sub(gone)? as u16;
    if end < start || end >= rows.get() {
        return None;
    }
    let from = if end == start { mark.col } else { 0 };
    let stop = right_prompt_at(screen, end, from, cols.get());
    Some(screen.contents_between(start, mark.col, end, stop))
}

/// Where the text on `row` stops short of a right-hand prompt: text that
/// reaches the last column after a gap of three or more blank cells.
/// `cols` when there is none.
fn right_prompt_at(screen: &vt100::Screen, row: u16, from: u16, cols: u16) -> u16 {
    let filled = |col: u16| screen.cell(row, col).is_some_and(vt100::Cell::has_contents);
    if cols < 2 || !filled(cols - 1) {
        return cols;
    }
    let mut blanks = 0;
    let mut col = cols - 1;
    while col > from {
        col -= 1;
        if filled(col) {
            blanks = 0;
        } else {
            blanks += 1;
            if blanks == 3 {
                // The gap begins here; what is typed ends before it.
                let mut stop = col;
                while stop > from && !filled(stop - 1) {
                    stop -= 1;
                }
                return stop;
            }
        }
    }
    cols
}

/// The path of a `file://host/path` URL, as a shell says where it is in
/// OSC 7, its percent escapes undone.
fn folder_of_url(url: &[u8]) -> Option<String> {
    let rest = url.strip_prefix(b"file://")?;
    let at = rest.iter().position(|b| *b == b'/')?;
    let path = &rest[at..];
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.iter().copied();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out).ok()
}

pub struct Mirror {
    parser: vt100::Parser<History>,
    scan: Scan,
    /// The main screen as it was when the program switched to the
    /// alternate one; `None` while the main screen is in use.
    main: Option<vt100::Screen>,
}

impl Mirror {
    pub fn new(rows: u16, cols: u16, scrollback: usize) -> Self {
        let history = History {
            lines: VecDeque::new(),
            limit: scrollback,
            open: false,
            scrolled: 0,
            input: None,
            marked: false,
            entered: None,
            folder: None,
            #[cfg(test)]
            longest_title: 0,
        };
        // Its own scrollback stays empty: rows that leave the screen go to
        // `History` instead.
        let parser = vt100::Parser::new_with_callbacks(nz(rows), nz(cols), 0, history);
        Self {
            parser,
            scan: Scan::default(),
            main: None,
        }
    }

    /// Reads what the shell wrote. Nothing a shell prints may grow the
    /// host: the screen and its scrollback are bounded here, and the one
    /// thing the parser keeps of its own, an operating system command
    /// until it ends, is bounded in the parser ([`crate::osc`]).
    pub fn feed(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            match self.scan.next(data) {
                Some((at, Found::AltScreen)) => {
                    // The switch takes effect at its final byte: the main
                    // screen is still the one shown until then.
                    self.parser.process(&data[..at]);
                    if !self.parser.screen().alternate_screen() {
                        self.main = Some(self.parser.screen().clone());
                    }
                    data = &data[at..];
                    // The final byte is processed with what follows.
                    let (head, rest) = data.split_at(1);
                    self.parser.process(head);
                    data = rest;
                }
                Some((at, Found::ClearScrollback)) => {
                    self.parser.process(&data[..=at]);
                    self.parser.callbacks_mut().lines.clear();
                    data = &data[at + 1..];
                }
                None => {
                    self.parser.process(data);
                    data = &[];
                }
            }
        }
        if !self.parser.screen().alternate_screen() {
            self.main = None;
        }
    }

    pub fn resize(&mut self, rows: u16, cols: u16) {
        self.parser.set_size(nz(rows), nz(cols));
    }

    pub fn alternate(&self) -> bool {
        self.parser.screen().alternate_screen()
    }

    /// Where the cursor is now, to find again after the screen scrolls.
    pub fn mark(&self) -> Mark {
        mark_of(self.parser.screen(), self.parser.callbacks().scrolled)
    }

    /// The shell marks its prompts (OSC 133): what it runs is read at its
    /// marks, not guessed from the keys.
    pub fn marked(&self) -> bool {
        self.parser.callbacks().marked
    }

    /// The line the shell just said it is running, once.
    pub fn take_entered(&mut self) -> Option<String> {
        self.parser.callbacks_mut().entered.take()
    }

    /// The folder the shell last said it is in, if it says.
    pub fn folder(&self) -> Option<&str> {
        self.parser.callbacks().folder.as_deref()
    }

    /// The text from `mark` to the end of the line the cursor is on, as
    /// the screen shows it: what was typed at a prompt that began at the
    /// mark. `None` when that is not one line anymore: its start
    /// scrolled away, a full-screen program took over, or the rows
    /// between are not one wrapped line.
    pub fn typed_since(&self, mark: Mark) -> Option<String> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            return None;
        }
        let (rows, _) = screen.size();
        let scrolled = self.parser.callbacks().scrolled;
        let start = u64::from(mark.row).checked_sub(scrolled.checked_sub(mark.scrolled)?)? as u16;
        let (cursor, _) = screen.cursor_position();
        if cursor < start || cursor >= rows.get() {
            return None;
        }
        // One line, wrapped: every row before the cursor's runs on.
        if !(start..cursor).all(|row| screen.row_wrapped(row)) {
            return None;
        }
        let mut end = cursor;
        while end + 1 < rows.get() && screen.row_wrapped(end) {
            end += 1;
        }
        text_from(screen, scrolled, mark, end)
    }

    /// What a new terminal is sent to show what this one shows: the
    /// scrollback as lines that scroll up off its screen, the main screen,
    /// then the alternate screen when a program is on it, then the
    /// program's input modes (application cursor keys, bracketed paste,
    /// mouse reporting) and the cursor's shape.
    pub fn replay(&self) -> Vec<u8> {
        let screen = self.parser.screen();
        let (rows, _) = screen.size();
        let mut out = String::new();
        let history = &self.parser.callbacks().lines;
        for line in history {
            out.push_str("\x1b[m");
            out.push_str(line);
            out.push_str("\r\n");
        }
        if !history.is_empty() {
            // Push the last of them off the screen too, into the
            // terminal's own scrollback, before the screen is drawn.
            out.push_str("\x1b[m");
            for _ in 1..rows.get() {
                out.push_str("\r\n");
            }
        }
        match (&self.main, screen.alternate_screen()) {
            (Some(main), true) => {
                out.push_str(&main.contents_formatted());
                // Saves the main screen's cursor, as the program's own
                // switch did, and clears the alternate screen.
                out.push_str("\x1b[?1049h");
                out.push_str(&screen.contents_formatted());
            }
            (None, true) => {
                out.push_str("\x1b[?1049h");
                out.push_str(&screen.contents_formatted());
            }
            (_, false) => out.push_str(&screen.contents_formatted()),
        }
        out.push_str(&screen.input_mode_formatted());
        out.into_bytes()
    }
}

/// A place on the screen ([`Mirror::mark`]).
#[derive(Debug, Clone, Copy)]
pub struct Mark {
    row: u16,
    col: u16,
    scrolled: u64,
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v.max(1)).expect("at least 1")
}

/// What [`Scan`] looks for in the shell's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// `CSI ? 47 h`, `CSI ? 1047 h` or `CSI ? 1049 h`: a program switching
    /// to the alternate screen.
    AltScreen,
    /// `CSI 3 J`: clear the scrollback (`clear` sends it).
    ClearScrollback,
}

/// Finds the few control sequences [`Mirror`] acts on itself, across the
/// chunks the output arrives in.
#[derive(Default)]
struct Scan {
    state: ScanState,
    private: bool,
    /// The parameters so far: at most a few, each at most a few digits.
    params: [u32; 4],
    count: usize,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ScanState {
    #[default]
    Ground,
    Escape,
    Csi,
}

impl Scan {
    /// The index of the final byte of the next sequence of interest in
    /// `data`, if there is one.
    fn next(&mut self, data: &[u8]) -> Option<(usize, Found)> {
        for (i, &b) in data.iter().enumerate() {
            match self.state {
                ScanState::Ground => {
                    if b == 0x1b {
                        self.state = ScanState::Escape;
                    }
                }
                ScanState::Escape => {
                    if b == b'[' {
                        self.state = ScanState::Csi;
                        self.private = false;
                        self.params = [0; 4];
                        self.count = 0;
                    } else if b != 0x1b {
                        self.state = ScanState::Ground;
                    }
                }
                ScanState::Csi => match b {
                    b'?' if self.count == 0 && self.params[0] == 0 => self.private = true,
                    b'0'..=b'9' => {
                        let p = &mut self.params[self.count.min(3)];
                        *p = p.saturating_mul(10).saturating_add((b - b'0') as u32);
                    }
                    b';' => self.count += 1,
                    0x40..=0x7e => {
                        self.state = ScanState::Ground;
                        let params = &self.params[..=self.count.min(3)];
                        if self.private
                            && b == b'h'
                            && params.iter().any(|p| matches!(p, 47 | 1047 | 1049))
                        {
                            return Some((i, Found::AltScreen));
                        }
                        if !self.private && b == b'J' && self.count == 0 && params[0] == 3 {
                            return Some((i, Found::ClearScrollback));
                        }
                    }
                    0x1b => self.state = ScanState::Escape,
                    // Intermediates and anything else: keep reading.
                    _ => {}
                },
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a shell prints cannot grow the host. A file that starts an
    /// operating system command and never ends it (`cat` of it in a kept
    /// shell is enough) used to be kept whole by the parser, megabyte
    /// after megabyte, until the host was stopped with every session and
    /// kept shell it held. Sent the ordinary way, and the way that got
    /// around the filter that once stood in front of the parser: an
    /// escape, a zero byte, and only then the `]`.
    #[test]
    fn a_command_without_end_does_not_grow_the_mirror() {
        for start in [&b"\x1b]0;"[..], &b"\x1b\x00]0;"[..]] {
            let mut mirror = Mirror::new(24, 80, 100);
            mirror.feed(b"before\r\n");
            mirror.feed(start);
            let chunk = vec![b'x'; 64 << 10];
            for _ in 0..64 {
                mirror.feed(&chunk);
            }
            mirror.feed(b"\x07after");
            // The parser was handed, and so had kept, no more than the
            // limit.
            let kept = mirror.parser.callbacks().longest_title;
            assert!(kept > 0 && kept <= crate::osc::OSC_MAX, "{start:?}: {kept}");
            // And the screen goes on as if the command had been short.
            let replay = String::from_utf8(mirror.replay()).unwrap();
            assert!(replay.contains("before") && replay.contains("after"));
            assert!(replay.len() < 16 << 10, "{}", replay.len());
        }
    }
}
