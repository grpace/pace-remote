//! The Keyboard Shortcuts sheet: every key the app keeps for itself, by
//! where it works. F1 or `?` opens it from a page, F1 from a Files tab, and
//! the Fleet page's menu and the strip's plus from anywhere, since a
//! terminal and a screen send those keys to their computer.

use crate::{
    app::{App, Dialog},
    theme::{self, Type},
    widgets::{self, Button},
    workspace::app_key,
};
use eframe::egui::{self, Color32, Event, Key, Modifiers, Sense, Ui, pos2, vec2};

/// One shortcut: what it does, and the keys for it. Several combinations
/// are alternatives.
type Row = (&'static str, Vec<Vec<&'static str>>);

fn on_screen(key: &'static str) -> Vec<&'static str> {
    vec!["Ctrl", "Alt", "Shift", key]
}

fn sections() -> Vec<(&'static str, Vec<Row>)> {
    let c = widgets::command_key();
    let tab_keys = || {
        vec![
            ("Next Tab", vec![vec!["Ctrl", "Tab"], vec!["Ctrl", "PgDn"]]),
            (
                "Previous Tab",
                vec![vec!["Ctrl", "Shift", "Tab"], vec!["Ctrl", "PgUp"]],
            ),
            ("Close the Tab", vec![app_key("W")]),
            ("Show the Tabs or the Page", vec![vec!["Ctrl", "`"]]),
        ]
    };
    let mut terminal = vec![
        ("Command Palette", vec![app_key("K")]),
        ("Copy", vec![app_key("C")]),
        ("Paste", vec![app_key("V")]),
        ("New Terminal Here", vec![app_key("T")]),
        ("Find", vec![app_key("F")]),
        ("Go to a Tab", vec![app_key("1–9")]),
    ];
    terminal.extend(tab_keys());
    terminal.push((
        "Scroll Back or Forward",
        vec![vec!["Shift", "PgUp"], vec!["Shift", "PgDn"]],
    ));
    let mut files = vec![
        ("Command Palette", vec![vec![c, "K"]]),
        ("Keyboard Shortcuts", vec![vec!["F1"]]),
        ("Open", vec![vec!["Enter"]]),
        ("Quick Look", vec![vec!["Space"]]),
        ("Up a Folder", vec![vec!["Backspace"]]),
        (
            "Back or Forward",
            vec![vec!["Alt", "Left"], vec!["Alt", "Right"]],
        ),
        ("Rename", vec![vec!["F2"]]),
        ("Delete", vec![vec!["Delete"]]),
        ("Refresh", vec![vec!["F5"]]),
        ("Download", vec![app_key("D")]),
        ("Upload", vec![app_key("U")]),
        ("New Folder", vec![app_key("N")]),
        ("Filter", vec![app_key("F")]),
        ("Type a Path", vec![app_key("L")]),
        ("Show Hidden Files", vec![app_key("H")]),
        ("Copy Path", vec![app_key("C")]),
        ("Open in Terminal", vec![app_key("T")]),
    ];
    files.extend(tab_keys());
    vec![
        (
            "On a Page",
            vec![
                ("Command Palette", vec![vec![c, "K"]]),
                ("Home", vec![vec![c, "1"]]),
                ("Fleet", vec![vec![c, "2"]]),
                ("This Computer", vec![vec![c, "3"]]),
                ("Settings", vec![vec![c, "4"]]),
                ("Find on This Page", vec![vec![c, "F"]]),
                ("Show the Tabs or the Page", vec![vec!["Ctrl", "`"]]),
                ("Keyboard Shortcuts", vec![vec!["F1"], vec!["?"]]),
            ],
        ),
        ("In the Terminal", terminal),
        (
            "On a Screen",
            vec![
                ("Command Palette", vec![on_screen("K")]),
                ("Capture Keys", vec![on_screen("G")]),
                ("Lock the Mouse", vec![on_screen("R")]),
                ("Full Screen", vec![on_screen("F")]),
                ("Pop Out", vec![on_screen("B")]),
                ("Side by Side", vec![on_screen("A")]),
                ("Next Monitor", vec![on_screen("N")]),
                ("Mute", vec![on_screen("S")]),
                ("Next Tab", vec![on_screen("PgDn")]),
                ("Previous Tab", vec![on_screen("PgUp")]),
                ("Send Ctrl+Alt+Del", vec![vec!["Ctrl", "Alt", "End"]]),
                ("Disconnect", vec![on_screen("Q")]),
            ],
        ),
        ("In Files", files),
    ]
}

/// One row: its name at the left, its keys at the right, alternatives
/// with "or" between them.
fn row(ui: &mut Ui, name: &str, combos: &[Vec<&'static str>]) {
    let p = theme::palette(ui.ctx());
    let height = theme::line(ui.ctx(), Type::Label) + theme::space::S2;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let g = widgets::galley(ui, name, Type::Label, p.text);
    ui.painter().galley(
        pos2(rect.left(), rect.center().y - g.size().y / 2.0),
        g,
        Color32::PLACEHOLDER,
    );
    let or = widgets::galley(ui, "or", Type::Small, p.muted);
    let gap = theme::space::S2;
    let width = combos
        .iter()
        .map(|c| widgets::keys_width(ui, c))
        .sum::<f32>()
        + (or.size().x + gap * 2.0) * combos.len().saturating_sub(1) as f32;
    let mut x = rect.right() - width;
    for (i, combo) in combos.iter().enumerate() {
        if i > 0 {
            ui.painter().galley(
                pos2(x + gap, rect.center().y - or.size().y / 2.0),
                or.clone(),
                Color32::PLACEHOLDER,
            );
            x += or.size().x + gap * 2.0;
        }
        x += widgets::paint_keys(ui, ui.painter(), pos2(x, rect.center().y), combo, false);
    }
}

impl App {
    /// F1 or `?` on a page, F1 in a Files tab.
    pub fn help_key(&mut self, ctx: &egui::Context) {
        if self.dialog.is_some() || self.taps.keys_taken() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let tab = self.work.focused(ctx);
        let files = tab && self.work.files_in_front();
        if tab && !files {
            return;
        }
        let asked = ctx.input_mut(|i| {
            let f1 = i.consume_key(Modifiers::NONE, Key::F1);
            let mark = !tab
                && i.events
                    .iter()
                    .position(|e| matches!(e, Event::Text(t) if t == "?"))
                    .map(|at| i.events.remove(at))
                    .is_some();
            f1 || mark
        });
        if asked {
            self.dialog = Some(Dialog::Shortcuts);
        }
    }

    pub fn shortcuts_dialog(&mut self, ui: &mut Ui) -> bool {
        let p = theme::palette(ui.ctx());
        widgets::dialog_title(ui, "Keyboard Shortcuts");
        widgets::sentence(
            ui,
            "A terminal and a screen send every other key to their computer.",
        );
        for (title, rows) in sections() {
            ui.add_space(theme::space::S2);
            widgets::text(ui, title, Type::Heading, p.text);
            for (name, combos) in &rows {
                row(ui, name, combos);
            }
        }
        let mut keep = true;
        widgets::dialog_buttons(ui, |ui| {
            if Button::secondary("Close").show(ui).clicked() {
                keep = false;
            }
        });
        keep
    }
}
