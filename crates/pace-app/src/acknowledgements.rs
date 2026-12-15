//! Settings, About, Acknowledgements: `THIRD_PARTY_NOTICES.md`, carried in
//! the program, shown as it is written, as the phone apps show it: its
//! headings as headings, each license's text as paragraphs that wrap at
//! the dialog's width, and the Markdown of its sentences (links, code,
//! bold) left out.
//!
//! The file is near a megabyte. Its blocks are read once, laid out a few
//! hundred at a time across passes, and only the ones in view are drawn.

use crate::{
    app::App,
    theme::{self, Type, space},
    widgets::{self, Button},
};
use eframe::egui::{self, Galley, Sense, Ui, pos2, vec2};
use std::{
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

const NOTICES: &str = include_str!("../../../THIRD_PARTY_NOTICES.md");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Title,
    Section,
    Heading,
    Text,
    Item,
    License,
}

struct Block {
    kind: Kind,
    text: String,
}

fn blocks() -> &'static [Block] {
    static BLOCKS: OnceLock<Vec<Block>> = OnceLock::new();
    BLOCKS.get_or_init(|| read(NOTICES))
}

/// The notices in blocks, as `Acknowledgements.swift` reads them.
fn read(text: &str) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut license: Option<Vec<&str>> = None;
    let mut comment = false;
    let end_paragraph = |blocks: &mut Vec<Block>, paragraph: &mut Vec<String>| {
        if !paragraph.is_empty() {
            blocks.push(Block {
                kind: Kind::Text,
                text: paragraph
                    .iter()
                    .map(|l| plain(l))
                    .collect::<Vec<_>>()
                    .join(" "),
            });
        }
        paragraph.clear();
    };
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if let Some(fenced) = &mut license {
            if line.starts_with("~~~") {
                let text = reflow(fenced);
                blocks.push(Block {
                    kind: Kind::License,
                    text,
                });
                license = None;
            } else {
                fenced.push(line);
            }
        } else if comment {
            if line.ends_with("-->") {
                comment = false;
            }
        } else if line.starts_with("<!--") {
            comment = !line.ends_with("-->");
        } else if line.starts_with("~~~") {
            end_paragraph(&mut blocks, &mut paragraph);
            license = Some(Vec::new());
        } else if let Some(rest) = line.strip_prefix("### ") {
            end_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block {
                kind: Kind::Heading,
                text: plain(rest),
            });
        } else if let Some(rest) = line.strip_prefix("## ") {
            end_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block {
                kind: Kind::Section,
                text: plain(rest),
            });
        } else if let Some(rest) = line.strip_prefix("# ") {
            end_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block {
                kind: Kind::Title,
                text: plain(rest),
            });
        } else if line.trim().is_empty() {
            end_paragraph(&mut blocks, &mut paragraph);
        } else if let Some(rest) = line.strip_prefix("- ") {
            // A list's items, one to a line, and the lines that carry one on.
            end_paragraph(&mut blocks, &mut paragraph);
            blocks.push(Block {
                kind: Kind::Item,
                text: format!("• {}", plain(rest)),
            });
        } else if line.starts_with("  ")
            && paragraph.is_empty()
            && blocks.last().is_some_and(|b| b.kind == Kind::Item)
        {
            let last = blocks.last_mut().expect("checked");
            last.text.push(' ');
            last.text.push_str(&plain(line.trim()));
        } else {
            paragraph.push(line.trim().to_owned());
        }
    }
    end_paragraph(&mut blocks, &mut paragraph);
    blocks
}

/// A license's text, written to be read at 70 or 80 columns, as
/// paragraphs that wrap at the dialog's width instead.
fn reflow(lines: &[&str]) -> String {
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join(" "));
            }
            current.clear();
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join(" "));
    }
    paragraphs.join("\n\n")
}

/// Markdown's marks out of a sentence: links keep their words.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let link = after.find("](").and_then(|close| {
            let target = &after[close + 2..];
            target.find(')').map(|end| (close, close + 2 + end + 1))
        });
        match link {
            Some((close, past)) if !after[..close].contains(']') => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..close]);
                rest = &after[past..];
            }
            _ => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

/// The blocks laid out so far at one width and in one palette: where
/// each one starts, and its galley.
#[derive(Clone, Default)]
struct Laid {
    width: f32,
    dark: bool,
    rows: Vec<(f32, Arc<Galley>)>,
    height: f32,
}

impl App {
    /// The Acknowledgements dialog. False once it is closed.
    pub fn acknowledgements_dialog(&mut self, ui: &mut Ui) -> bool {
        let p = theme::palette(ui.ctx());
        widgets::dialog_title(ui, "Acknowledgements");
        let width = ui.available_width().floor();
        let key = egui::Id::unique("acknowledgements-laid");
        let mut laid: Laid = ui.data(|d| d.get_temp(key)).unwrap_or_default();
        if laid.width != width || laid.dark != ui.visuals().dark_mode {
            laid = Laid {
                width,
                dark: ui.visuals().dark_mode,
                ..Default::default()
            };
        }
        // A few hundred blocks a pass: the dialog opens at once, and the
        // rest follows while the first page is read.
        let all = blocks();
        let started = Instant::now();
        while laid.rows.len() < all.len() && started.elapsed() < Duration::from_millis(6) {
            let block = &all[laid.rows.len()];
            let (t, top, color) = match block.kind {
                Kind::Title => (Type::Title, space::S1, p.text),
                Kind::Section => (Type::Title, space::S8, p.text),
                Kind::Heading => (Type::Heading, space::S6, p.text),
                Kind::Text => (Type::Body, space::S3, p.text),
                Kind::Item => (Type::Small, space::S1, p.text),
                Kind::License => (Type::Small, space::S3, p.muted),
            };
            let format = egui::TextFormat {
                font_id: theme::font(ui.ctx(), t),
                color,
                line_height: Some(theme::line(ui.ctx(), t)),
                extra_letter_spacing: theme::tracking(ui.ctx(), t),
                ..Default::default()
            };
            let mut job = egui::text::LayoutJob::single_section(block.text.clone(), format);
            job.wrap.max_width = width;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let top = if laid.rows.is_empty() { 0.0 } else { top };
            let y = laid.height + top;
            laid.height = y + galley.size().y;
            laid.rows.push((y, galley));
        }
        if laid.rows.len() < all.len() {
            ui.ctx().request_repaint();
        }
        if all.is_empty() {
            widgets::sentence(ui, "This build carries no notices file.");
        } else {
            let (rect, _) = ui.allocate_exact_size(vec2(width, laid.height), Sense::hover());
            let clip = ui.clip_rect();
            // The first row whose bottom is in view, by halves.
            let first = laid
                .rows
                .partition_point(|(y, g)| rect.top() + y + g.size().y < clip.top());
            for (y, galley) in &laid.rows[first..] {
                let at = pos2(rect.left(), rect.top() + y);
                if at.y > clip.bottom() {
                    break;
                }
                ui.painter().galley(at, galley.clone(), p.text);
            }
        }
        ui.data_mut(|d| d.insert_temp(key, laid));
        let mut keep = true;
        widgets::dialog_buttons(ui, |ui| {
            if Button::secondary("Close").show(ui).clicked() {
                keep = false;
            }
        });
        keep
    }
}
