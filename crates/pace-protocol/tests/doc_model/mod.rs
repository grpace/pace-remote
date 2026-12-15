//! A reading of `docs/protocol.md` for the tests that keep it in step with
//! the code (`tests/docs.rs` here and in `pace-network`, which includes this
//! file by path). It knows only what those tests need: which names the
//! document gives in code spans, and where.
//!
//! A *place* is somewhere a document says one thing: a paragraph, a list
//! item, one cell of a table, or a table's first column (the field names of
//! a structure). An object is documented when one place names all of its
//! keys together.

#![allow(dead_code)]

use serde_json::Value;
use std::collections::BTreeSet;

pub const DOC: &str = include_str!("../../../../docs/protocol.md");

#[derive(Debug, Default)]
pub struct Place {
    /// The number of the section it is in: `4.2`, `8`.
    pub section: String,
    pub names: BTreeSet<String>,
    /// The sections it points to ("section 4.3").
    pub refs: Vec<String>,
}

pub struct Row {
    pub section: String,
    pub header: Vec<String>,
    pub cells: Vec<String>,
}

pub struct Doc {
    pub places: Vec<Place>,
    pub rows: Vec<Row>,
}

/// The code spans of a line of Markdown.
fn spans(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        let ticks = rest[start..].len() - rest[start..].trim_start_matches('`').len();
        let body = &rest[start + ticks..];
        let Some(end) = body.find(&"`".repeat(ticks)) else {
            break;
        };
        out.push(body[..end].trim());
        rest = &body[end + ticks..];
    }
    out
}

/// The names a piece of text gives: each code span, and each quoted word
/// inside one (`` `{"id", "name"}` `` names `id` and `name`).
pub fn names_in(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for span in spans(text) {
        out.insert(span.to_owned());
        for (i, part) in span.split('"').enumerate() {
            if i % 2 == 1 {
                out.insert(part.to_owned());
            }
        }
    }
    out
}

/// The section numbers a piece of text points to: "section 4.3",
/// "sections 10.4 and 10.5", "Section 12".
fn refs_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = text.to_lowercase();
    for (i, _) in lower.match_indices("section") {
        let after = &lower[i + "section".len()..];
        let after = after.strip_prefix('s').unwrap_or(after);
        for word in after.split_whitespace().take(5) {
            let number = word.trim_end_matches([',', ')', ':', ';']);
            let number = number.trim_end_matches('.');
            if !number.is_empty() && number.chars().all(|c| c.is_ascii_digit() || c == '.') {
                out.push(number.to_owned());
            } else if !matches!(word, "and" | "to") {
                break;
            }
        }
    }
    out
}

/// A table row's cells, split on `|` outside code spans.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut ticks = 0;
    for c in line
        .trim()
        .trim_start_matches('|')
        .trim_end_matches('|')
        .chars()
    {
        match c {
            '`' => {
                ticks ^= 1;
                cell.push(c);
            }
            '|' if ticks == 0 => out.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
    }
    out.push(cell.trim().to_owned());
    out
}

fn place(section: &str, text: &str) -> Place {
    Place {
        section: section.to_owned(),
        names: names_in(text),
        refs: refs_in(text),
    }
}

pub fn read() -> Doc {
    let mut doc = Doc {
        places: Vec::new(),
        rows: Vec::new(),
    };
    let mut section = String::new();
    let mut fenced = false;
    let mut paragraph = String::new();
    let mut header: Option<Vec<String>> = None;
    let mut first_column = String::new();

    let flush = |doc: &mut Doc, section: &str, paragraph: &mut String| {
        if !paragraph.is_empty() {
            doc.places.push(place(section, paragraph));
            paragraph.clear();
        }
    };

    for line in DOC.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let in_table = trimmed.starts_with('|');
        if !in_table && header.is_some() {
            doc.places.push(place(&section, &first_column));
            first_column.clear();
            header = None;
        }
        if in_table {
            flush(&mut doc, &section, &mut paragraph);
            let row = cells(trimmed);
            if row
                .iter()
                .all(|c| c.chars().all(|c| matches!(c, '-' | ':')))
            {
                continue;
            }
            match &header {
                None => header = Some(row),
                Some(h) => {
                    first_column.push_str(&row[0]);
                    first_column.push(' ');
                    for cell in &row {
                        doc.places.push(place(&section, cell));
                    }
                    doc.rows.push(Row {
                        section: section.clone(),
                        header: h.clone(),
                        cells: row,
                    });
                }
            }
            continue;
        }
        if trimmed.starts_with('#') {
            flush(&mut doc, &section, &mut paragraph);
            let title = trimmed.trim_start_matches('#').trim();
            let number = title.split_whitespace().next().unwrap_or("");
            let number = number.trim_end_matches('.');
            if number.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                section = number.to_owned();
            }
            continue;
        }
        let item = trimmed.starts_with("- ")
            || trimmed
                .split_once(". ")
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if trimmed.is_empty() || item {
            flush(&mut doc, &section, &mut paragraph);
        }
        paragraph.push_str(line);
        paragraph.push('\n');
    }
    flush(&mut doc, &section, &mut paragraph);
    doc
}

impl Doc {
    fn in_section(&self, number: &str) -> impl Iterator<Item = &Place> {
        let prefix = format!("{number}.");
        self.places
            .iter()
            .filter(move |p| p.section == number || p.section.starts_with(&prefix))
    }

    /// Whether one place names every key of `keys`.
    pub fn names_together(&self, keys: &BTreeSet<String>) -> bool {
        self.places.iter().any(|p| keys.is_subset(&p.names))
    }

    /// Checks a tagged message (`tag` is `type`, `action`, `kind`...): the
    /// table row whose first cell names it, in a table whose first column
    /// is headed by the tag, must name all of `keys` in its Fields cell, or
    /// point to a section with a place that does.
    pub fn row_names(&self, tag: &str, name: &str, keys: &BTreeSet<String>) -> Result<(), String> {
        let rows: Vec<&Row> = self
            .rows
            .iter()
            .filter(|r| {
                names_in(&r.header[0]).contains(tag) && names_in(&r.cells[0]).contains(name)
            })
            .collect();
        if rows.is_empty() {
            return Err(format!(
                "no table row for `{tag}` `{name}` (a table whose first column is headed `{tag}`)"
            ));
        }
        for row in &rows {
            let fields = row.header.iter().position(|h| h == "Fields");
            let cell = fields.map_or_else(|| row.cells.join(" | "), |i| row.cells[i].clone());
            let here = place(&row.section, &cell);
            if keys.is_subset(&here.names)
                || here
                    .refs
                    .iter()
                    .any(|r| self.in_section(r).any(|p| keys.is_subset(&p.names)))
            {
                return Ok(());
            }
        }
        let missing: Vec<_> = keys
            .iter()
            .filter(|k| {
                !rows
                    .iter()
                    .any(|r| names_in(&r.cells.join(" ")).contains(*k))
            })
            .collect();
        Err(format!(
            "`{tag}` `{name}` (section {}): its row's Fields cell, or a section it points to, \
             does not name all of {keys:?}{}",
            rows[0].section,
            if missing.is_empty() {
                String::new()
            } else {
                format!("; not in the row at all: {missing:?}")
            }
        ))
    }
}

/// Every object in `value` below the top, with its keys. An object under
/// a key in `skip` is not taken, only what it holds: it is checked another
/// way.
pub fn nested_objects(value: &Value, skip: &[&str], out: &mut Vec<BTreeSet<String>>) {
    let children: Vec<(Option<&String>, &Value)> = match value {
        Value::Object(map) => map.iter().map(|(k, v)| (Some(k), v)).collect(),
        Value::Array(items) => items.iter().map(|v| (None, v)).collect(),
        _ => return,
    };
    for (key, v) in children {
        if let Value::Object(inner) = v
            && !key.is_some_and(|k| skip.contains(&k.as_str()))
        {
            out.push(inner.keys().cloned().collect());
        }
        nested_objects(v, skip, out);
    }
}
