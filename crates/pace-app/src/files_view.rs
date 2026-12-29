//! A Files tab drawn (brand/README.md, "Terminal and File List"): the bar
//! (Back, Forward, Up, the path, the filter and the tab's buttons), the
//! list with its column heads, and a line at the foot. The list draws
//! only the rows in view, from an order kept until the folder, the sort,
//! the filter or Show Hidden Files changes, so a folder of tens of
//! thousands of entries scrolls as one of ten does.

use crate::{
    files::{self, Ask, Browse, Counted, Folder, Item, Peek, size_words},
    fleet::Status,
    shell::State,
    theme::{self, Type, radius, size, space},
    widgets::{self, Button, Icon, IconButton, MenuRow},
    workspace::{self, Place, app_key, is_app},
};
use eframe::egui::{
    self, Color32, CornerRadius, Event, EventFilter, Id, Key, Modifiers, Rect, Sense, Stroke,
    StrokeKind, Ui, Vec2, pos2, vec2,
};
use pace_network::lock::Locked;
use pace_ssh::files::{self as sftp, Kind};
use std::{cmp::Ordering, collections::HashSet, path::PathBuf};

mod dialogs;
mod parts;
mod transfers;

pub use dialogs::*;
use parts::*;
pub use transfers::*;

/// A column of the list, to sort by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Name,
    Size,
    Modified,
    Kind,
}

/// A name being typed into the list: a rename, or a new folder's.
struct Edit {
    /// The name it had; `None` for a new folder.
    old: Option<String>,
    text: String,
    /// Select the name (less its extension) on the next frame.
    fresh: bool,
}

/// What a Files tab asks of the app: dialogs, transfers, a terminal.
pub enum Act {
    Download(Vec<String>),
    DownloadTo(Vec<String>),
    /// The Upload dialog, for the folder shown.
    Upload(String),
    /// Files dropped on the list: upload them to the folder shown.
    UploadPaths(String, Vec<PathBuf>),
    Delete(Vec<(String, Kind)>),
    Peek(String),
    /// Open in Terminal: a new terminal tab in this folder.
    Terminal(String),
    Reconnect,
    /// Nothing here reaches the computer: the tab goes.
    Close,
}

/// One Files tab: its session and how it is being looked at.
pub struct FilesTab {
    pub browse: Browse,
    back: Vec<String>,
    forward: Vec<String>,
    pub sort: Column,
    pub ascending: bool,
    pub hidden: bool,
    filter: String,
    filter_open: bool,
    focus_filter: bool,
    /// The order rows are drawn in: indexes into the folder's items.
    view: Vec<u32>,
    /// What `view` was made from.
    view_of: Option<(String, u64, Column, bool, bool, String)>,
    selected: HashSet<String>,
    /// The row the keyboard is on, by name.
    cursor: Option<String>,
    /// The keyboard moved to it last, so its ring shows: a click chooses a
    /// row by its fill alone.
    ring: bool,
    anchor: Option<String>,
    edit: Option<Edit>,
    /// The path being typed, while the path bar is a field.
    path_edit: Option<String>,
    focus_path: bool,
    typed: String,
    typed_at: f64,
    /// Scroll the cursor's row into view.
    reveal: bool,
    /// Give the list the keyboard on the next frame.
    pub focus_next: bool,
    /// Moves asked for while the folder was locked, made after.
    nav: Vec<Nav>,
}

/// A move between folders, made once the folder is no longer locked.
enum Nav {
    Go(String),
    Back,
    Forward,
    Up,
    Refresh,
}

/// What a Files tab is drawn with from outside it.
pub struct Info<'a> {
    pub tab: u64,
    /// A dialog is open: keys are theirs.
    pub busy: bool,
    /// Files on their way, by path on the computer, and how far along.
    pub on_way: &'a [(String, f32)],
    pub checked: Option<(Status, Option<Option<u16>>)>,
}

pub fn list_id(tab: u64) -> Id {
    Id::unique(("files-list", tab))
}
pub fn filter_id(tab: u64) -> Id {
    Id::unique(("files-filter", tab))
}
pub fn path_id(tab: u64) -> Id {
    Id::unique(("files-path", tab))
}
fn edit_id(tab: u64) -> Id {
    Id::unique(("files-edit", tab))
}

/// Compares names as a person reads them: `file2` before `file10`.
fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    while !a.is_empty() && !b.is_empty() {
        if a[0].is_ascii_digit() && b[0].is_ascii_digit() {
            let da = a.iter().take_while(|c| c.is_ascii_digit()).count();
            let db = b.iter().take_while(|c| c.is_ascii_digit()).count();
            let (na, nb) = (&a[..da], &b[..db]);
            let (ta, tb) = (
                &na[na.iter().take_while(|c| **c == b'0').count()..],
                &nb[nb.iter().take_while(|c| **c == b'0').count()..],
            );
            let o = ta.len().cmp(&tb.len()).then(ta.cmp(tb));
            if o != Ordering::Equal {
                return o;
            }
            a = &a[da..];
            b = &b[db..];
        } else {
            let o = a[0].cmp(&b[0]);
            if o != Ordering::Equal {
                return o;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}

/// What a file is, in a word, from its kind and its name's ending.
pub fn kind_word(item: &Item) -> &'static str {
    match item.meta.kind {
        Kind::Folder => "Folder",
        Kind::Link if item.target == Some(Kind::Folder) => "Link to Folder",
        Kind::Link if item.broken => "Broken Link",
        Kind::Link => "Link",
        Kind::Other => "Special",
        Kind::File => {
            let ext = item
                .key
                .rsplit_once('.')
                .map(|(_, e)| e)
                .filter(|_| !item.key.starts_with('.') || item.key.matches('.').count() > 1)
                .unwrap_or("");
            match ext {
                "txt" | "md" | "log" | "csv" | "rst" => "Text",
                "rs" | "py" | "js" | "ts" | "go" | "c" | "h" | "cpp" | "hpp" | "java" | "sh"
                | "rb" | "swift" | "kt" | "html" | "css" | "json" | "yaml" | "yml" | "toml"
                | "xml" | "conf" | "ini" | "cfg" | "sql" | "lua" | "php" => "Code",
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "heic" | "tif"
                | "tiff" => "Image",
                "zip" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "7z" | "zst" | "rar" => "Archive",
                "pdf" => "PDF",
                "mp4" | "mkv" | "mov" | "webm" | "avi" => "Video",
                "mp3" | "flac" | "wav" | "ogg" | "m4a" | "opus" => "Audio",
                "doc" | "docx" | "odt" | "rtf" => "Document",
                "xls" | "xlsx" | "ods" => "Spreadsheet",
                "iso" | "img" | "dmg" | "qcow2" => "Disk Image",
                _ => "File",
            }
        }
    }
}

fn modified_words(t: Option<u64>) -> String {
    match t.and_then(|t| chrono::DateTime::from_timestamp(t.min(i64::MAX as u64) as i64, 0)) {
        Some(t) => t
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => "–".into(),
    }
}

impl FilesTab {
    pub fn new(browse: Browse) -> Self {
        Self {
            browse,
            back: Vec::new(),
            forward: Vec::new(),
            sort: Column::Name,
            ascending: true,
            hidden: false,
            filter: String::new(),
            filter_open: false,
            focus_filter: false,
            view: Vec::new(),
            view_of: None,
            selected: HashSet::new(),
            ring: false,
            cursor: None,
            anchor: None,
            edit: None,
            path_edit: None,
            focus_path: false,
            typed: String::new(),
            typed_at: 0.0,
            reveal: false,
            focus_next: true,
            nav: Vec::new(),
        }
    }

    /// Makes the moves asked for while the folder was locked.
    fn apply_nav(&mut self) {
        for nav in std::mem::take(&mut self.nav) {
            match nav {
                Nav::Go(p) => self.go(p),
                Nav::Back => self.go_back(),
                Nav::Forward => self.go_forward(),
                Nav::Up => self.go_up(),
                Nav::Refresh => self.refresh(),
            }
        }
    }

    /// Goes to the folder `path`, remembering this one for Back.
    pub fn go(&mut self, path: String) {
        let here = self.browse.path();
        if path == here {
            return;
        }
        if !here.is_empty() {
            self.back.push(here);
        }
        self.forward.clear();
        self.show(path);
    }

    fn show(&mut self, path: String) {
        // What was typed to find a name belongs to the folder left.
        self.typed.clear();
        self.selected.clear();
        self.cursor = None;
        self.anchor = None;
        self.edit = None;
        self.filter.clear();
        self.filter_open = false;
        self.browse.ask(Ask::List(path));
    }

    fn go_back(&mut self) {
        if let Some(p) = self.back.pop() {
            self.forward.push(self.browse.path());
            let child = self.browse.path();
            self.show(p);
            self.cursor_to_child(&child);
        }
    }

    fn go_forward(&mut self) {
        if let Some(p) = self.forward.pop() {
            self.back.push(self.browse.path());
            self.show(p);
        }
    }

    fn go_up(&mut self) {
        let here = self.browse.path();
        let up = sftp::parent(&here);
        if up != here {
            self.go(up);
            self.cursor_to_child(&here);
        }
    }

    /// After going up or back, the keyboard lands on the folder left.
    fn cursor_to_child(&mut self, child: &str) {
        let name = sftp::file_name(child).to_owned();
        self.selected.insert(name.clone());
        self.cursor = Some(name);
        self.ring = true;
        self.reveal = true;
    }

    pub fn refresh(&mut self) {
        let path = self.browse.path();
        self.browse.ask(Ask::List(path));
    }

    pub fn open_filter(&mut self) {
        self.filter_open = true;
        self.focus_filter = true;
    }

    /// The order rows are drawn in, made again when what it was made
    /// from changed.
    fn order(&mut self, folder: &Folder) {
        let key = (
            folder.path.clone(),
            folder.changed,
            self.sort,
            self.ascending,
            self.hidden,
            self.filter.clone(),
        );
        if self.view_of.as_ref() == Some(&key) {
            return;
        }
        let words: Vec<String> = self
            .filter
            .to_lowercase()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        self.view.clear();
        self.view.extend(
            folder
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| self.hidden || !it.hidden())
                .filter(|(_, it)| words.iter().all(|w| it.key.contains(w.as_str())))
                .map(|(i, _)| i as u32),
        );
        let items = &folder.items;
        let (sort, asc) = (self.sort, self.ascending);
        self.view.sort_by(|&a, &b| {
            let (a, b) = (&items[a as usize], &items[b as usize]);
            let folder_first = (b.meta.kind == Kind::Folder).cmp(&(a.meta.kind == Kind::Folder));
            if folder_first != Ordering::Equal {
                return folder_first;
            }
            let by = match sort {
                Column::Name => Ordering::Equal,
                Column::Size => a.meta.size.cmp(&b.meta.size),
                Column::Modified => a.meta.modified.cmp(&b.meta.modified),
                Column::Kind => kind_word(a).cmp(kind_word(b)),
            };
            let o = by
                .then_with(|| natural(&a.key, &b.key))
                .then_with(|| a.name.cmp(&b.name));
            if asc { o } else { o.reverse() }
        });
        // A selection that is no longer listed goes.
        if self.view_of.as_ref().map(|v| &v.0) != Some(&folder.path) || folder.done {
            let names: HashSet<&str> = self
                .view
                .iter()
                .map(|&i| items[i as usize].name.as_str())
                .collect();
            self.selected.retain(|n| names.contains(n.as_str()));
            if self
                .cursor
                .as_ref()
                .is_some_and(|c| !names.contains(c.as_str()))
                && folder.done
            {
                self.cursor = None;
            }
        }
        self.view_of = Some(key);
    }

    fn cursor_index(&self, folder: &Folder) -> Option<usize> {
        let c = self.cursor.as_ref()?;
        self.view
            .iter()
            .position(|&i| folder.items.get(i as usize).is_some_and(|it| it.name == *c))
    }

    /// What is selected, in the list's order; the cursor's row when
    /// nothing is.
    fn chosen(&self, folder: &Folder) -> Vec<(String, Kind)> {
        let mut out: Vec<(String, Kind)> = self
            .view
            .iter()
            .filter_map(|&i| folder.items.get(i as usize))
            .filter(|it| self.selected.contains(&it.name))
            .map(|it| (sftp::join(&folder.path, &it.name), it.meta.kind))
            .collect();
        if out.is_empty()
            && let Some(i) = self.cursor_index(folder)
        {
            let it = &folder.items[self.view[i] as usize];
            out.push((sftp::join(&folder.path, &it.name), it.meta.kind));
        }
        out
    }

    /// Moves the keyboard to row `i`, selecting it (or the rows from the
    /// anchor, with Shift).
    fn move_to(&mut self, folder: &Folder, i: usize, extend: bool) {
        let Some(&at) = self.view.get(i) else { return };
        let name = folder.items[at as usize].name.clone();
        if extend {
            let anchor = self
                .anchor
                .as_ref()
                .and_then(|a| {
                    self.view
                        .iter()
                        .position(|&j| folder.items[j as usize].name == *a)
                })
                .unwrap_or(i);
            self.selected.clear();
            let (lo, hi) = (anchor.min(i), anchor.max(i));
            for &j in &self.view[lo..=hi] {
                self.selected.insert(folder.items[j as usize].name.clone());
            }
        } else {
            self.selected.clear();
            self.selected.insert(name.clone());
            self.anchor = Some(name.clone());
        }
        self.cursor = Some(name);
        self.ring = true;
        self.reveal = true;
    }

    /// Opens a row: a folder (or a link, which may be one) is gone into,
    /// a file looked at.
    fn open(&mut self, folder: &Folder, i: usize, acts: &mut Vec<Act>) {
        let Some(&at) = self.view.get(i) else { return };
        let it = &folder.items[at as usize];
        let path = sftp::join(&folder.path, &it.name);
        // A link to a folder is gone into as one; its path stays the
        // link's, as a shell's `cd` keeps it.
        let folder_like = it.meta.kind == Kind::Folder || it.target == Some(Kind::Folder);
        if folder_like {
            self.nav.push(Nav::Go(path));
        } else {
            acts.push(Act::Peek(path));
        }
    }

    /// Starts renaming the cursor's row.
    fn rename(&mut self, folder: &Folder) {
        if let Some(i) = self.cursor_index(folder) {
            let name = folder.items[self.view[i] as usize].name.clone();
            self.edit = Some(Edit {
                text: name.clone(),
                old: Some(name),
                fresh: true,
            });
        }
    }

    pub fn new_folder(&mut self) {
        self.edit = Some(Edit {
            old: None,
            text: "New Folder".into(),
            fresh: true,
        });
        self.reveal = true;
    }

    /// Ends a rename or a new folder: sends it when the name is one.
    fn commit(&mut self, folder: &Folder) -> Option<String> {
        let edit = self.edit.take()?;
        let name = edit.text.trim().to_owned();
        if Some(&name) == edit.old.as_ref() || name.is_empty() {
            return None;
        }
        if !sftp::listed_name_ok(&name) {
            return Some("A name can't be empty, . or .., or hold a /.".into());
        }
        let to = sftp::join(&folder.path, &name);
        match edit.old {
            Some(old) => {
                self.browse.ask(Ask::Rename {
                    from: sftp::join(&folder.path, &old),
                    to,
                });
            }
            None => self.browse.ask(Ask::Mkdir(to)),
        }
        self.selected.clear();
        self.selected.insert(name.clone());
        self.cursor = Some(name);
        self.reveal = true;
        None
    }

    /// The folder to open a terminal in: the one selected, else this one.
    fn terminal_dir(&self, folder: &Folder) -> String {
        match self.chosen(folder).as_slice() {
            [(p, Kind::Folder)] => p.clone(),
            _ => folder.path.clone(),
        }
    }
}

fn corner(r: f32) -> CornerRadius {
    CornerRadius::same(r.round().clamp(0.0, 255.0) as u8)
}

/// What a finished download's button is called: a Mac's own word for
/// its file manager.
const SHOW_IN_FOLDER: &str = if cfg!(target_os = "macos") {
    "Show in Finder"
} else {
    "Show in Folder"
};

/// Draws a Files tab in `rect` and handles its keys. Returns what it asks
/// of the app.
pub fn show(ui: &mut Ui, tab: &mut FilesTab, rect: Rect, info: &Info) -> Vec<Act> {
    let ctx = ui.ctx().clone();
    let p = theme::palette(&ctx);
    let mut acts = Vec::new();
    // The pages' side margin where there is room for it, so a Files tab
    // lines up with the page it opened from; less on a narrow window.
    let side = (rect.width() * 0.04).clamp(space::S3, space::S10);
    let inner = rect.shrink2(vec2(side, space::S4));
    let control = theme::density(&ctx).control.max(size::ICON_BUTTON);
    let state = tab.browse.state();
    let shared = tab.browse.shared.clone();
    // The order first: everything below reads it.
    tab.order(&shared.locked().folder);

    // ---------------------------------------------------------- the bar
    let bar = Rect::from_min_size(inner.min, vec2(inner.width(), control));
    let mut x = bar.left();
    let icon =
        |ui: &mut Ui, x: &mut f32, icon: Icon, name: &str, keys: &[&str], on: bool, id: &str| {
            let r = Rect::from_min_size(
                pos2(*x, bar.center().y - size::ICON_BUTTON / 2.0),
                Vec2::splat(size::ICON_BUTTON),
            );
            *x += size::ICON_BUTTON + space::S1;
            let resp = ui.interact(
                r,
                Id::unique((id, info.tab)),
                if on { Sense::click() } else { Sense::hover() },
            );
            IconButton::new(icon, name)
                .enabled(on)
                .keys(keys)
                .paint(ui, r, &resp);
            resp.clicked() && on
        };
    let (can_back, can_fwd) = (!tab.back.is_empty(), !tab.forward.is_empty());
    let here = tab.browse.path();
    let can_up = sftp::parent(&here) != here && !here.is_empty();
    if icon(
        ui,
        &mut x,
        Icon::ArrowLeft,
        "Back",
        &["Alt", "Left"],
        can_back,
        "files-back",
    ) {
        tab.go_back();
    }
    if icon(
        ui,
        &mut x,
        Icon::ArrowRight,
        "Forward",
        &["Alt", "Right"],
        can_fwd,
        "files-forward",
    ) {
        tab.go_forward();
    }
    if icon(
        ui,
        &mut x,
        Icon::ArrowUp,
        "Up a Folder",
        &["Backspace"],
        can_up,
        "files-up",
    ) {
        tab.go_up();
    }
    // At the right, right to left: Upload, Download, then the icons.
    let mut right = bar.right();
    let button_at = |ui: &mut Ui, right: &mut f32, b: Button| -> bool {
        let w = b.width(ui);
        let r = Rect::from_min_size(
            pos2(
                *right - w,
                bar.center().y - theme::density(ui.ctx()).control / 2.0,
            ),
            vec2(w, theme::density(ui.ctx()).control),
        );
        *right -= w + space::S2;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| b.show(ui))
            .inner
            .clicked()
    };
    let live = matches!(state, State::Live);
    let any_chosen = {
        let s = shared.locked();
        !tab.chosen(&s.folder).is_empty()
    };
    let upload_keys = app_key("U");
    let download_keys = app_key("D");
    if button_at(
        ui,
        &mut right,
        Button::secondary(&pace_client::files_words(String::new()).upload_files)
            .icon(Icon::Upload)
            .keys(&upload_keys)
            .enabled(live),
    ) {
        acts.push(Act::Upload(here.clone()));
    }
    if button_at(
        ui,
        &mut right,
        Button::secondary("Download")
            .icon(Icon::Download)
            .keys(&download_keys)
            .disabled_because(!any_chosen, "Choose what to download in the list"),
    ) {
        let s = shared.locked();
        let chosen: Vec<String> = tab.chosen(&s.folder).into_iter().map(|(p, _)| p).collect();
        drop(s);
        acts.push(Act::Download(chosen));
    }
    right -= space::S1;
    let iconr = |ui: &mut Ui,
                 right: &mut f32,
                 ic: Icon,
                 name: &str,
                 keys: &[&str],
                 on: bool,
                 toggled: bool,
                 id: &str| {
        let r = Rect::from_min_size(
            pos2(
                *right - size::ICON_BUTTON,
                bar.center().y - size::ICON_BUTTON / 2.0,
            ),
            Vec2::splat(size::ICON_BUTTON),
        );
        *right -= size::ICON_BUTTON + space::S1;
        let resp = ui.interact(
            r,
            Id::unique((id, info.tab)),
            if on { Sense::click() } else { Sense::hover() },
        );
        IconButton::new(ic, name)
            .enabled(on)
            .on(toggled)
            .keys(keys)
            .paint(ui, r, &resp);
        resp.clicked() && on
    };
    let (new_keys, hidden_keys, filter_keys) = (app_key("N"), app_key("H"), app_key("F"));
    if iconr(
        ui,
        &mut right,
        Icon::FolderPlus,
        "New Folder",
        &new_keys,
        live,
        false,
        "files-new",
    ) {
        tab.new_folder();
    }
    if iconr(
        ui,
        &mut right,
        Icon::Refresh,
        "Refresh",
        &["F5"],
        live,
        false,
        "files-refresh",
    ) {
        tab.refresh();
    }
    if iconr(
        ui,
        &mut right,
        Icon::Eye,
        "Show Hidden Files",
        &hidden_keys,
        true,
        tab.hidden,
        "files-hidden",
    ) {
        tab.hidden = !tab.hidden;
    }
    // The filter: a search field while open, else its button.
    if tab.filter_open {
        let w = 200.0f32.min((right - x) * 0.4).max(120.0);
        let r = Rect::from_min_size(
            pos2(
                right - w,
                bar.center().y - theme::density(&ctx).control / 2.0,
            ),
            vec2(w, theme::density(&ctx).control),
        );
        right -= w + space::S2;
        let field = ui
            .scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                let h = theme::density(ui.ctx()).control;
                widgets::search_field(ui, filter_id(info.tab), &mut tab.filter, "Filter", w, h)
            })
            .inner;
        if std::mem::take(&mut tab.focus_filter) {
            field.request_focus();
        }
        if field.has_focus() {
            let (esc, enter, down) = ui.input(|i| {
                (
                    i.key_pressed(Key::Escape),
                    i.key_pressed(Key::Enter),
                    i.key_pressed(Key::ArrowDown),
                )
            });
            if esc {
                tab.filter.clear();
                tab.filter_open = false;
                tab.focus_next = true;
            } else if enter || down {
                tab.focus_next = true;
            }
        } else if field.lost_focus() && tab.filter.is_empty() {
            tab.filter_open = false;
        }
    } else if iconr(
        ui,
        &mut right,
        Icon::Search,
        "Filter",
        &filter_keys,
        true,
        false,
        "files-filter-button",
    ) {
        tab.open_filter();
    }

    // The path: the folders as quiet buttons, or a field while typed.
    let path_rect = Rect::from_min_max(
        pos2(x + space::S1, bar.top()),
        pos2(right - space::S1, bar.bottom()),
    );
    path_bar(ui, tab, path_rect, info, &mut acts);

    // ---------------------------------------------- banners and the list
    let mut top = bar.bottom() + space::S2;
    let problem = shared.locked().problem.clone();
    if let Some((title, detail)) = problem {
        let r = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), 400.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
        let press = widgets::banner(
            &mut child,
            widgets::Tone::Failed,
            &title,
            &detail,
            None,
            true,
        );
        top += child.min_rect().height() + space::S2;
        if press.dismissed {
            shared.locked().problem = None;
        }
    }
    let foot_h = theme::line(&ctx, Type::Small);
    let head_h = theme::line(&ctx, Type::Small) + space::S2;
    let head = Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), head_h));
    let list = Rect::from_min_max(
        pos2(inner.left(), head.bottom()),
        pos2(inner.right(), inner.bottom() - foot_h - space::S2),
    );
    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - foot_h), inner.max);

    // Columns, right to left; Kind and then Modified go when it is narrow.
    let mono = theme::font(&ctx, Type::Code);
    let date_w = ctx.fonts_mut(|f| f.glyph_width(&mono, '0')) * 16.0 + 2.0;
    let size_w = 80.0;
    let kind_w = 96.0;
    let gap = space::S4;
    let show_kind = list.width() >= 640.0;
    let show_date = list.width() >= 440.0;
    let mut cx = list.right() - space::S2;
    let kind_x = if show_kind {
        cx -= kind_w;
        let at = cx;
        cx -= gap;
        Some(at)
    } else {
        None
    };
    let date_x = if show_date {
        cx -= date_w;
        let at = cx;
        cx -= gap;
        Some(at)
    } else {
        None
    };
    let size_right = cx;
    cx -= size_w + gap;
    let name_x = list.left() + space::S2 + size::ICON + space::S2;
    let name_w = (cx - name_x).max(40.0);

    // The column heads: a click sorts by it, again reverses.
    // Each column's place: its left edge, its width, and whether its head
    // sits at its right.
    type Spot = Option<(f32, f32, bool)>;
    let heads: [(Column, &str, Spot); 4] = [
        (Column::Name, "Name", Some((name_x, name_w, false))),
        (
            Column::Size,
            "Size",
            Some((size_right - size_w, size_w, true)),
        ),
        (
            Column::Modified,
            "Modified",
            date_x.map(|x| (x, date_w, false)),
        ),
        (Column::Kind, "Kind", kind_x.map(|x| (x, kind_w, false))),
    ];
    for (col, label, place) in heads {
        let Some((hx, hw, right_aligned)) = place else {
            continue;
        };
        let on = tab.sort == col;
        let g = widgets::galley(ui, label, Type::Small, if on { p.text } else { p.muted });
        let total = g.size().x + if on { space::S1 + space::S3 } else { 0.0 };
        let tx = if right_aligned { hx + hw - total } else { hx };
        let r = Rect::from_min_size(
            pos2(tx - space::S1, head.top()),
            vec2(total + space::S2, head.height()),
        );
        let resp = ui.interact(
            r,
            Id::unique(("files-head", info.tab, label)),
            Sense::click(),
        );
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, on, format!("Sort by {label}"))
        });
        if resp.hovered() {
            ui.painter()
                .rect_filled(r, corner(radius::KEY), p.row_hover);
        }
        ui.painter().galley(
            pos2(tx, head.center().y - g.size().y / 2.0),
            g.clone(),
            p.text,
        );
        if on {
            let ir = Rect::from_center_size(
                pos2(
                    tx + g.size().x + space::S1 + space::S3 / 2.0,
                    head.center().y,
                ),
                Vec2::splat(space::S3),
            );
            widgets::draw_icon(
                ui.painter(),
                if tab.ascending {
                    Icon::ChevronUp
                } else {
                    Icon::ChevronDown
                },
                ir,
                p.text,
            );
        }
        widgets::focus_ring(ui, &resp, r, radius::KEY);
        if resp.clicked() {
            if on {
                tab.ascending = !tab.ascending;
            } else {
                tab.sort = col;
                tab.ascending = true;
            }
        }
    }
    ui.painter().hline(
        list.x_range(),
        head.bottom() - 0.5,
        Stroke::new(size::BORDER, p.border),
    );

    // The list takes the keyboard as one control; its rows draw on top.
    let lid = list_id(info.tab);
    let list_resp = ui.interact(list, lid, Sense::click());
    list_resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::List,
            true,
            format!("Files on {}", tab.browse.shown),
        )
    });
    if std::mem::take(&mut tab.focus_next) && !info.busy && tab.edit.is_none() {
        list_resp.request_focus();
    }
    // A click on the list's empty part clears the choice. Enter and Space
    // on the focused list are egui's "click" too: those are its keys.
    if list_resp.clicked() && ctx.input(|i| i.pointer.any_click()) {
        list_resp.request_focus();
        tab.selected.clear();
    }
    let focused = list_resp.has_focus();
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                lid,
                EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
    }
    let row_h =
        (theme::density(&ctx).control - space::S1).max(theme::line(&ctx, Type::Label) + space::S2);

    let s = shared.locked();
    tab.order(&s.folder);
    // Keys, while the list has the keyboard.
    if focused && !info.busy && tab.edit.is_none() {
        keys_in_list(ui, tab, &s.folder, &mut acts, list.height() / row_h);
    }
    let n = tab.view.len();
    let editing_new = tab.edit.as_ref().is_some_and(|e| e.old.is_none());
    let rows = n + editing_new as usize;
    let cursor = tab.cursor_index(&s.folder);
    let mut commit = false;
    let mut cancel = false;
    let mut clicked: Option<(String, Modifiers, bool)> = None;
    let mut menu: Option<MenuPick> = None;
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    child.set_clip_rect(list.intersect(ui.clip_rect()));
    // Rows touch: show_rows counts the spacing in each row's height.
    child.spacing_mut().item_spacing.y = 0.0;
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(("files-scroll", info.tab))
        .auto_shrink(false)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if std::mem::take(&mut tab.reveal) {
        let at = if editing_new {
            Some(0)
        } else {
            cursor.map(|c| c + editing_new as usize)
        };
        if let Some(at) = at {
            // Into view, without moving when it is already there.
            let state = egui::scroll_area::State::load(
                &ctx,
                child.make_persistent_id(("files-scroll", info.tab)),
            );
            let offset = state.map_or(0.0, |s| s.clamped_offset().y);
            let y = at as f32 * row_h;
            let to = if y < offset {
                Some(y)
            } else if y + row_h > offset + list.height() {
                Some(y + row_h - list.height())
            } else {
                None
            };
            if let Some(to) = to {
                scroll = scroll.vertical_scroll_offset(to.max(0.0));
            }
        }
    }
    let folder_path = s.folder.path.clone();
    scroll.show_rows(&mut child, row_h, rows, |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for r in range {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
            if editing_new && r == 0 {
                let edit = tab.edit.as_mut().expect("checked");
                paint_icon(ui, rect, Kind::Folder, &p);
                (commit, cancel) = name_field(ui, info.tab, rect, name_x, name_w, edit);
                continue;
            }
            let vi = r - editing_new as usize;
            let item = &s.folder.items[tab.view[vi] as usize];
            // A row takes clicks; the list is the one control that takes the
            // keyboard, so Tab does not stop at each of 20,000 rows.
            let resp = ui.interact(
                rect,
                Id::unique(("files-row", info.tab, &item.name)),
                Sense::CLICK,
            );
            let selected = tab.selected.contains(&item.name);
            resp.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::Role::ListItem,
                    true,
                    selected,
                    format!("{}, {}", item.shown, kind_word(item)),
                )
            });
            let hover = theme::animate(
                ui.ctx(),
                resp.id.with("hover"),
                !selected && resp.hovered(),
                theme::Motion::State,
            );
            // A chosen row is lit in the accent's soft tint: the surface
            // alone barely shows on the list's ground.
            if selected {
                ui.painter()
                    .rect_filled(rect, corner(radius::CONTROL), p.accent_soft);
            } else if hover > 0.0 {
                ui.painter().rect_filled(
                    rect,
                    corner(radius::CONTROL),
                    widgets::lerp_color(Color32::TRANSPARENT, p.row_hover, hover),
                );
            }
            if focused && tab.ring && cursor == Some(vi) {
                ui.painter().rect_stroke(
                    rect.shrink(1.0),
                    corner(radius::CONTROL - 1.0),
                    Stroke::new(size::FOCUS_RING, p.accent),
                    StrokeKind::Inside,
                );
            }
            paint_icon(ui, rect, item.meta.kind, &p);
            let fg = if selected { p.accent_text } else { p.text };
            let renaming = tab
                .edit
                .as_ref()
                .is_some_and(|e| e.old.as_deref() == Some(item.name.as_str()));
            if renaming {
                let edit = tab.edit.as_mut().expect("checked");
                (commit, cancel) = name_field(ui, info.tab, rect, name_x, name_w, edit);
            } else {
                let g = widgets::elided(ui, &item.shown, Type::Label, fg, name_w);
                ui.painter()
                    .galley(pos2(name_x, rect.center().y - g.size().y / 2.0), g, fg);
            }
            if item.meta.kind != Kind::Folder {
                let g = widgets::galley(ui, size_words(item.meta.size), Type::Code, p.muted);
                ui.painter().galley(
                    pos2(size_right - g.size().x, rect.center().y - g.size().y / 2.0),
                    g,
                    p.muted,
                );
            }
            if let Some(dx) = date_x {
                let g =
                    widgets::galley(ui, modified_words(item.meta.modified), Type::Code, p.muted);
                ui.painter()
                    .galley(pos2(dx, rect.center().y - g.size().y / 2.0), g, p.muted);
            }
            if let Some(kx) = kind_x {
                let g = widgets::elided(ui, kind_word(item), Type::Small, p.muted, kind_w);
                ui.painter()
                    .galley(pos2(kx, rect.center().y - g.size().y / 2.0), g, p.muted);
            }
            // A file on its way: the 4-point bar under its row.
            let full = sftp::join(&folder_path, &item.name);
            if let Some((_, f)) = info.on_way.iter().find(|(p, _)| *p == full) {
                let track = Rect::from_min_size(
                    pos2(name_x, rect.bottom() - space::S1 - 1.0),
                    vec2(rect.right() - space::S2 - name_x, space::S1),
                );
                ui.painter()
                    .rect_filled(track, corner(space::S0_5), p.border);
                // The fill moves to each new value (brand/README.md, "Motion").
                let f = theme::glide(
                    ui.ctx(),
                    Id::unique(("on-way-bar", &full)),
                    f.clamp(0.0, 1.0),
                );
                ui.painter().rect_filled(
                    Rect::from_min_size(track.min, vec2(track.width() * f, track.height())),
                    corner(space::S0_5),
                    p.accent,
                );
            }
            if item.odd {
                widgets::tooltip(ui, &resp, "Its name holds characters shown as escapes", &[]);
            }
            if resp.clicked() {
                clicked = Some((item.name.clone(), ui.input(|i| i.modifiers), false));
            }
            if resp.double_clicked() {
                clicked = Some((item.name.clone(), Modifiers::NONE, true));
            }
            if resp.secondary_clicked() && !selected {
                clicked = Some((item.name.clone(), Modifiers::NONE, false));
            }
            widgets::context_menu(&resp).show(|ui| {
                if let Some(pick) = row_menu(ui, item, &tab.selected) {
                    menu = Some(pick);
                    ui.close();
                }
            });
        }
    });
    // An empty folder, or one that could not be read: said in the list.
    let folder = &s.folder;
    if folder.done && tab.view.is_empty() && !editing_new {
        let words = match &folder.error {
            Some(e) => {
                let (t, d) = files::words(e, "open this folder", &tab.browse.shown);
                Some((t, d))
            }
            None => {
                let [t, d] = <[String; 2]>::try_from(pace_client::folder_empty(
                    !tab.filter.is_empty(),
                    !folder.items.is_empty(),
                    false,
                ))
                .unwrap_or_default();
                Some((t, d))
            }
        };
        if let Some((t, d)) = words {
            let mut c = ui.new_child(
                egui::UiBuilder::new().max_rect(list.shrink2(vec2(space::S2, space::S4))),
            );
            c.spacing_mut().item_spacing.y = space::S1;
            widgets::text(&mut c, t, Type::Heading, p.text);
            widgets::text(&mut c, d, Type::Body, p.muted);
        }
    }

    // The foot: how many, what is chosen, and how the listing goes.
    let shown_n = tab.view.len();
    let chosen = tab.selected.len();
    let mut foot_words = if !folder.done && live {
        format!("Listing… {} so far", group(folder.items.len()))
    } else {
        let mut w = format!(
            "{} item{}",
            group(shown_n),
            if shown_n == 1 { "" } else { "s" }
        );
        let hidden_n = folder.items.len().saturating_sub(shown_n);
        if hidden_n > 0 && tab.filter.is_empty() && !tab.hidden {
            w.push_str(&format!(" · {} hidden", group(hidden_n)));
        } else if hidden_n > 0 {
            w.push_str(&format!(" of {}", group(folder.items.len())));
        }
        if chosen > 0 {
            // The files' sizes; a folder's size is not known without
            // reading all it holds.
            let files: Vec<u64> = tab
                .view
                .iter()
                .map(|&i| &folder.items[i as usize])
                .filter(|it| tab.selected.contains(&it.name) && it.meta.kind != Kind::Folder)
                .map(|it| it.meta.size)
                .collect();
            w.push_str(&format!(" · {} chosen", group(chosen)));
            if !files.is_empty() {
                w.push_str(&format!(", {}", size_words(files.iter().sum())));
            }
        }
        // Cut at the most entries, or at the most bytes of names, a
        // listing holds: the count says which it came to.
        if folder.truncated {
            w.push_str(&format!(
                " · too many to list: only the first {} are shown",
                group(folder.items.len())
            ));
        }
        if folder.dropped > 0 {
            w.push_str(&format!(
                " · {} name{} no folder can hold left out",
                folder.dropped,
                if folder.dropped == 1 { "" } else { "s" }
            ));
        }
        w
    };
    if let Some((done, total)) = s.deleting {
        foot_words = format!("Deleting… {} of {}", group(done), group(total));
    }
    let listing = (!folder.done && live) || s.deleting.is_some();
    drop(s);
    let mut fx = foot.left() + space::S2;
    if listing {
        widgets::paint_spinner(
            ui.painter(),
            &ctx,
            Rect::from_center_size(pos2(fx + 6.0, foot.center().y), Vec2::splat(12.0)),
            p.muted,
        );
        fx += 12.0 + space::S2;
    }
    let g = widgets::elided(ui, &foot_words, Type::Small, p.muted, foot.right() - fx);
    ui.painter()
        .galley(pos2(fx, foot.center().y - g.size().y / 2.0), g, p.muted);

    // What the clicks and the menu chose, unless the folder changed
    // under them meanwhile.
    let drawn = tab.view_of.as_ref().map(|v| v.0.clone());
    {
        let s = shared.locked();
        tab.order(&s.folder);
        if tab.view_of.as_ref().map(|v| &v.0) != drawn.as_ref() {
            clicked = None;
            menu = None;
        }
        let at = clicked.as_ref().and_then(|(name, m, d)| {
            let vi = tab.view.iter().position(|&i| {
                s.folder
                    .items
                    .get(i as usize)
                    .is_some_and(|it| it.name == *name)
            })?;
            Some((vi, *m, *d))
        });
        if let Some((vi, m, double)) = at {
            list_resp.request_focus();
            if double {
                tab.open(&s.folder, vi, &mut acts);
            } else if m.command || m.ctrl {
                let name = s.folder.items[tab.view[vi] as usize].name.clone();
                if !tab.selected.remove(&name) {
                    tab.selected.insert(name.clone());
                }
                tab.cursor = Some(name.clone());
                tab.anchor = Some(name);
            } else {
                tab.move_to(&s.folder, vi, m.shift);
            }
            tab.ring = false;
        }
        if commit {
            if let Some(why) = tab.commit(&s.folder) {
                drop(s);
                shared.locked().problem = Some(("Couldn't use that name".into(), why));
            }
            tab.focus_next = true;
        } else if cancel {
            tab.edit = None;
            tab.focus_next = true;
        }
    }
    if let Some(pick) = menu {
        let s = shared.locked();
        tab.order(&s.folder);
        let chosen = tab.chosen(&s.folder);
        match pick {
            MenuPick::Open => {
                if let Some(i) = tab.cursor_index(&s.folder) {
                    tab.open(&s.folder, i, &mut acts);
                }
            }
            MenuPick::Peek => {
                if let Some((p, _)) = chosen.first() {
                    acts.push(Act::Peek(p.clone()));
                }
            }
            MenuPick::Download => {
                acts.push(Act::Download(chosen.into_iter().map(|(p, _)| p).collect()))
            }
            MenuPick::DownloadTo => acts.push(Act::DownloadTo(
                chosen.into_iter().map(|(p, _)| p).collect(),
            )),
            MenuPick::Rename => tab.rename(&s.folder),
            MenuPick::CopyPath => {
                let text = chosen
                    .iter()
                    .map(|(p, _)| pace_client::path_to_copy(p))
                    .collect::<Vec<_>>()
                    .join("\n");
                ctx.copy_text(text);
            }
            MenuPick::Terminal => acts.push(Act::Terminal(tab.terminal_dir(&s.folder))),
            MenuPick::Delete => acts.push(Act::Delete(chosen)),
        }
    }

    tab.apply_nav();

    // Files dragged over the window: where they will go.
    let (hovering, dropped) = ctx.input(|i| {
        (
            !i.raw.hovered_files.is_empty(),
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect::<Vec<_>>(),
        )
    });
    // The place that would take them lights in a state's time.
    let lit = theme::animate(
        &ctx,
        Id::unique(("files-drop", info.tab)),
        hovering && live,
        theme::Motion::State,
    );
    if lit > 0.0 {
        let r = list.shrink(space::S1);
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(lit);
        painter.rect(
            r,
            corner(radius::CONTROL),
            p.accent_soft,
            Stroke::new(size::FOCUS_RING, p.accent),
            StrokeKind::Inside,
        );
        let g = widgets::galley(
            ui,
            format!("Drop to upload to {}", sftp::shown_name(&here)),
            Type::Label,
            p.accent_text,
        );
        painter.galley(r.center() - g.size() / 2.0, g, p.accent_text);
        ctx.request_repaint();
    }
    if !dropped.is_empty() && live {
        acts.push(Act::UploadPaths(here.clone(), dropped));
    }

    // Not live: what happened, over the list (which stays).
    let place = Place {
        bottom: false,
        below: Some(Rect::from_min_size(
            list.min - vec2(0.0, space::S2),
            vec2(0.0, 0.0),
        )),
    };
    match state {
        State::Live => {}
        State::Connecting => {
            workspace::status_banner(
                ui,
                list,
                place,
                None,
                &format!("Connecting to {}…", tab.browse.shown),
                "",
                None,
            );
        }
        State::Reconnecting(e) => {
            let detail = format!("{} The list stays until it's back.", e.since());
            if workspace::status_banner(
                ui,
                list,
                place,
                None,
                &e.title,
                &detail,
                Some(e.action(true)),
            ) {
                acts.push(Act::Reconnect);
            }
        }
        State::Ended(e) => {
            let e = workspace::explain(e, &tab.browse.member, info.checked);
            let lamp = if e.failed {
                widgets::Lamp::Failed
            } else {
                widgets::Lamp::Idle
            };
            let enter = focused && ui.input(|i| i.key_pressed(Key::Enter));
            // A computer out of the fleet: no try reaches it, so the tab
            // offers Close.
            if workspace::status_banner(
                ui,
                list,
                place,
                Some(lamp),
                &e.title,
                &e.since(),
                Some(e.action(false)),
            ) || enter
            {
                acts.push(if e.removed {
                    Act::Close
                } else {
                    Act::Reconnect
                });
            }
        }
    }
    acts
}

/// A count with thousands marked: 20,000.
pub fn group(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Whether a Files tab's list or one of its fields has the keyboard.
pub fn has_keyboard(ctx: &egui::Context, tab: u64) -> bool {
    ctx.memory(|m| {
        [list_id(tab), filter_id(tab), path_id(tab), edit_id(tab)]
            .iter()
            .any(|id| m.has_focus(*id))
    })
}
