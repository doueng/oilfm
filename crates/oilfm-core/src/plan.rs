//! The planner: a snapshot and the edited buffers in, an ordered list of operations out.
//!
//! The planner is a pure function. It refuses anything ambiguous rather than guessing, and it only
//! ever plans a delete for an entry that was shown in a buffer and is now missing from every one.

use crate::buffer::Line;
use crate::listing::{Kind, Snapshot};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

/// One operation, with absolute paths. Sources are where the entry is when the operation runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Moves an entry to the trash.
    Delete { id: u64, path: PathBuf, kind: Kind },
    /// Renames or moves an entry. Run in two phases through temporary names, so swaps and cycles work.
    Move { id: u64, from: PathBuf, to: PathBuf, kind: Kind },
    /// Copies an entry (recursively for a directory).
    Copy { id: u64, from: PathBuf, to: PathBuf, kind: Kind },
    /// Creates a directory, with any missing parents below the buffer's directory.
    CreateDir { path: PathBuf },
    /// Creates an empty file, with any missing parents below the buffer's directory.
    CreateFile { path: PathBuf },
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::Delete { path, .. } => write!(f, "DELETE {}", path.display()),
            Op::Move { from, to, .. } if from.parent() == to.parent() => {
                write!(f, "RENAME {} -> {}", from.display(), to.file_name().unwrap_or_default().to_string_lossy())
            }
            Op::Move { from, to, .. } => write!(f, "MOVE {} -> {}", from.display(), to.display()),
            Op::Copy { from, to, .. } => write!(f, "COPY {} -> {}", from.display(), to.display()),
            Op::CreateDir { path } => write!(f, "CREATE {}/", path.display()),
            Op::CreateFile { path } => write!(f, "CREATE {}", path.display()),
        }
    }
}

/// The ordered operations: deletes, then moves, then copies, then creates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub ops: Vec<Op>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Every path the plan deletes, as the confirmation shows them.
    pub fn deletes(&self) -> Vec<&Path> {
        self.ops
            .iter()
            .filter_map(|op| match op {
                Op::Delete { path, .. } => Some(path.as_path()),
                _ => None,
            })
            .collect()
    }
}

/// Why a set of edits cannot be applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanError {
    pub dir: PathBuf,
    /// The 1-based buffer line, when one line is at fault.
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(n) => write!(f, "{}:{}: {}", self.dir.display(), n, self.message),
            None => write!(f, "{}: {}", self.dir.display(), self.message),
        }
    }
}

/// Checks one path component typed by the user.
fn check_component(name: &str) -> Result<(), String> {
    if name.is_empty() {
        Err("empty name".into())
    } else if name == "." || name == ".." {
        Err(format!("'{name}' is not a usable name"))
    } else if name.contains('\0') {
        Err("name contains NUL".into())
    } else if name.contains('/') {
        Err(format!("'{name}' contains '/'"))
    } else {
        Ok(())
    }
}

/// Where an id occurs across the buffers.
struct Occurrence<'a> {
    dir: &'a Path,
    line: &'a Line,
}

/// Plans the operations that turn the snapshot's shown entries into the edited buffers.
///
/// `buffers` maps a directory read into `snapshot` to the lines of its edited buffer. A directory
/// with no buffer is untouched. On error nothing is planned, and all problems are reported.
pub fn plan(snapshot: &Snapshot, buffers: &BTreeMap<PathBuf, Vec<Line>>) -> Result<Plan, Vec<PlanError>> {
    let mut errors = Vec::new();
    let err = |errors: &mut Vec<PlanError>, dir: &Path, line: Option<usize>, message: String| {
        errors.push(PlanError { dir: dir.to_owned(), line, message });
    };

    // Index occurrences of known ids, and check every line on its own.
    let mut occurrences: BTreeMap<u64, Vec<Occurrence>> = BTreeMap::new();
    for (dir, lines) in buffers {
        if !snapshot.dirs.contains_key(dir) {
            err(&mut errors, dir, None, "directory was never read".into());
            continue;
        }
        for line in lines {
            match line.id {
                Some(id) => match snapshot.entry(id) {
                    None => err(&mut errors, dir, Some(line.number), format!("unknown entry id {id}")),
                    Some(entry) => {
                        if let Err(m) = check_component(&line.name) {
                            err(&mut errors, dir, Some(line.number), m);
                        } else if line.dir != (entry.kind == Kind::Dir) {
                            err(&mut errors, dir, Some(line.number),
                                format!("cannot change '{}' between file and directory", entry.name));
                        }
                        occurrences.entry(id).or_default().push(Occurrence { dir, line });
                    }
                },
                None => {
                    for part in line.name.split('/') {
                        if let Err(m) = check_component(part) {
                            err(&mut errors, dir, Some(line.number), m);
                            break;
                        }
                    }
                }
            }
        }
    }

    // Names in each directory's final listing must be unique (hidden names count). A new line
    // `a/b` claims `a` as a directory, which may be shared with other directories of that name.
    for (dir, lines) in buffers {
        let Some(snap) = snapshot.dirs.get(dir) else { continue };
        let mut claimed: BTreeMap<&str, (bool, usize)> = BTreeMap::new(); // name -> (mergeable dir, line)
        for line in lines {
            let (first, mergeable) = match line.id {
                None => match line.name.split_once('/') {
                    Some((first, _)) => (first, true),
                    None => (line.name.as_str(), line.dir),
                },
                Some(_) => (line.name.as_str(), false),
            };
            if snap.hidden.contains(first) {
                err(&mut errors, dir, Some(line.number), format!("'{first}' already exists (hidden)"));
            }
            match claimed.get(first) {
                Some(&(other_mergeable, other)) if !(mergeable && other_mergeable) => {
                    err(&mut errors, dir, Some(line.number), format!("'{first}' is also on line {other}"));
                }
                Some(_) => {}
                None => {
                    claimed.insert(first, (mergeable, line.number));
                }
            }
        }
    }

    // New lines must not create the same path twice, nor one path as both a file and a directory.
    for (dir, lines) in buffers {
        let mut kinds: BTreeMap<PathBuf, bool> = BTreeMap::new(); // path -> is dir
        for line in lines.iter().filter(|l| l.id.is_none()) {
            let parts: Vec<&str> = line.name.split('/').collect();
            let mut path = dir.clone();
            for (i, part) in parts.iter().enumerate() {
                path.push(part);
                let is_dir = i + 1 < parts.len() || line.dir;
                match kinds.get(&path) {
                    Some(&true) if is_dir => {}
                    Some(_) => {
                        err(&mut errors, dir, Some(line.number),
                            format!("'{}' is created twice", path.strip_prefix(dir).unwrap_or(&path).display()));
                        break;
                    }
                    None => {
                        kinds.insert(path.clone(), is_dir);
                    }
                }
            }
        }
    }

    // Decide each shown entry's fate in a directory that has a buffer.
    let mut deletes = Vec::new();
    let mut moves = Vec::new();
    let mut copies = Vec::new();
    let mut displaced: BTreeSet<PathBuf> = BTreeSet::new(); // dirs deleted or moved away
    for dir in buffers.keys() {
        let Some(snap) = snapshot.dirs.get(dir) else { continue };
        for &id in &snap.shown {
            let entry = &snapshot.entries[&id];
            let found = occurrences.get(&id).map(Vec::as_slice).unwrap_or_default();
            if found.is_empty() {
                deletes.push(Op::Delete { id, path: entry.path(), kind: entry.kind });
                displaced.insert(entry.path());
                continue;
            }
            let kept = found.iter().position(|o| o.dir == entry.dir && o.line.name == entry.name);
            let primary = kept
                .or_else(|| found.iter().position(|o| o.dir == entry.dir))
                .unwrap_or(0);
            let final_path = found[primary].dir.join(&found[primary].line.name);
            if kept.is_none() {
                moves.push(Op::Move { id, from: entry.path(), to: final_path.clone(), kind: entry.kind });
                displaced.insert(entry.path());
            }
            for (i, o) in found.iter().enumerate() {
                if i != primary {
                    copies.push(Op::Copy { id, from: final_path.clone(), to: o.dir.join(&o.line.name), kind: entry.kind });
                }
            }
        }
    }

    // Ids whose home directory has no buffer: copying them is fine, moving is not, since the
    // missing line in an unopened buffer cannot be seen.
    for (&id, found) in &occurrences {
        let entry = &snapshot.entries[&id];
        if !buffers.contains_key(&entry.dir) {
            for o in found {
                copies.push(Op::Copy { id, from: entry.path(), to: o.dir.join(&o.line.name), kind: entry.kind });
            }
        }
    }

    // A directory whose buffer changed must not itself be moved or deleted, nor sit inside one
    // that is; and nothing may be copied or moved out from inside a displaced directory.
    let under_displaced = |p: &Path| displaced.iter().any(|d| p.starts_with(d));
    for (dir, lines) in buffers {
        if changed(snapshot, dir, lines) && under_displaced(dir) {
            err(&mut errors, dir, None,
                "this directory has edits but is itself moved or deleted; save one level at a time".into());
        }
    }
    for op in moves.iter().chain(copies.iter()) {
        let (Op::Move { from, .. } | Op::Copy { from, .. }) = op else { continue };
        let source = match op {
            Op::Copy { id, .. } => snapshot.entries[id].path(),
            _ => from.clone(),
        };
        if displaced.iter().any(|d| source != *d && source.starts_with(d)) {
            err(&mut errors, source.parent().unwrap_or(&source), None,
                format!("'{}' is inside a directory that is moved or deleted; save one level at a time", source.display()));
        }
        if let Op::Copy { id, kind: Kind::Dir, .. } = op {
            let original = snapshot.entries[id].path();
            if let Some(lines) = buffers.get(&original) {
                if changed(snapshot, &original, lines) {
                    err(&mut errors, &original, None,
                        "this directory has edits and is also copied; save one first".into());
                }
            }
        }
        if let Op::Move { from, to, kind: Kind::Dir, .. } | Op::Copy { from, to, kind: Kind::Dir, .. } = op {
            if to.starts_with(from) {
                err(&mut errors, to.parent().unwrap_or(to), None,
                    format!("cannot put '{}' inside itself", from.display()));
            }
        }
    }

    let mut creates = Vec::new();
    for (dir, lines) in buffers {
        let mut seen_dirs = BTreeSet::new();
        for line in lines.iter().filter(|l| l.id.is_none()) {
            let path = dir.join(&line.name);
            if line.dir {
                if seen_dirs.insert(path.clone()) {
                    creates.push(Op::CreateDir { path });
                }
            } else {
                creates.push(Op::CreateFile { path });
            }
        }
    }

    if !errors.is_empty() {
        errors.sort_by(|a, b| (&a.dir, a.line).cmp(&(&b.dir, b.line)));
        errors.dedup();
        return Err(errors);
    }
    let mut ops = deletes;
    ops.extend(moves);
    ops.extend(copies);
    ops.extend(creates);
    Ok(Plan { ops })
}

/// Whether a buffer differs from the directory's shown entries.
pub fn changed(snapshot: &Snapshot, dir: &Path, lines: &[Line]) -> bool {
    let shown: BTreeSet<(u64, &str)> = snapshot.shown(dir).iter().map(|e| (e.id, e.name.as_str())).collect();
    let now: BTreeSet<(u64, &str)> = lines.iter().filter_map(|l| l.id.map(|id| (id, l.name.as_str()))).collect();
    lines.iter().any(|l| l.id.is_none()) || shown != now || now.len() != lines.len()
}

/// A short summary per kind, for the confirmation's title.
pub fn summary(plan: &Plan) -> String {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for op in &plan.ops {
        let key = match op {
            Op::Delete { .. } => "delete",
            Op::Move { from, to, .. } if from.parent() == to.parent() => "rename",
            Op::Move { .. } => "move",
            Op::Copy { .. } => "copy",
            Op::CreateDir { .. } | Op::CreateFile { .. } => "create",
        };
        *counts.entry(key).or_default() += 1;
    }
    counts.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", ")
}
