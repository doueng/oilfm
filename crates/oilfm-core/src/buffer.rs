//! A directory as text: one line per entry, `/<id> <name>`, directories ending in `/`.
//!
//! The id prefix is what ties an edited line back to the entry it came from; the GUI conceals it.
//! A line without one is a new entry.

use crate::listing::{Kind, Snapshot};
use std::path::Path;

/// One parsed line of a buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// 1-based line number in the buffer, for error messages.
    pub number: usize,
    pub id: Option<u64>,
    /// The name without the trailing `/` of a directory.
    pub name: String,
    pub dir: bool,
}

/// How an entry is written: its name, with `/` after a directory.
pub fn display_name(name: &str, kind: Kind) -> String {
    match kind {
        Kind::Dir => format!("{name}/"),
        _ => name.to_owned(),
    }
}

pub fn format_line(id: u64, name: &str, kind: Kind) -> String {
    format!("/{id:03} {}", display_name(name, kind))
}

/// The buffer text for a read directory.
pub fn render(snapshot: &Snapshot, dir: &Path) -> String {
    let mut out = String::new();
    for entry in snapshot.shown(dir) {
        out.push_str(&format_line(entry.id, &entry.name, entry.kind));
        out.push('\n');
    }
    out
}

/// Splits a line into its id prefix, if it has one, and the rest.
pub fn split_id(line: &str) -> (Option<u64>, &str) {
    if let Some(rest) = line.strip_prefix('/') {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with(' ') {
            if let Ok(id) = rest[..digits].parse() {
                return (Some(id), &rest[digits + 1..]);
            }
        }
    }
    (None, line)
}

/// Parses a buffer. Blank lines are ignored. A new line's name is trimmed; an existing entry's
/// name is kept exactly, so an untouched line never reads as a rename.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let (id, rest) = split_id(raw);
        let rest = if id.is_some() { rest } else { rest.trim() };
        if rest.trim().is_empty() {
            continue;
        }
        let (name, dir) = match rest.strip_suffix('/') {
            Some(stripped) => (stripped.to_owned(), true),
            None => (rest.to_owned(), false),
        };
        lines.push(Line { number: index + 1, id, name, dir });
    }
    lines
}
