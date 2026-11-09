//! The executor: checks the disk still matches the snapshot, then runs a plan.

use crate::listing::{Kind, Snapshot, Stamp};
use crate::plan::{Op, Plan};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

/// Where deleted entries go. The real one is the freedesktop trash; tests use a directory.
pub trait Trash {
    fn trash(&mut self, path: &Path) -> io::Result<()>;
}

/// A trash that moves entries into one directory, renaming on collision. For tests and as a fallback.
pub struct DirTrash {
    pub dir: PathBuf,
    count: usize,
}

impl DirTrash {
    pub fn new(dir: impl Into<PathBuf>) -> DirTrash {
        DirTrash { dir: dir.into(), count: 0 }
    }
}

impl Trash for DirTrash {
    fn trash(&mut self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        self.count += 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        rename_or_copy(path, &self.dir.join(format!("{}-{name}", self.count)))
    }
}

#[derive(Debug)]
pub enum ApplyError {
    /// The disk no longer matches the snapshot. Nothing was changed.
    Stale(Vec<String>),
    /// An operation failed after `done` operations had run.
    Failed { done: usize, op: String, error: io::Error },
}

impl fmt::Display for ApplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::Stale(why) => write!(f, "changed on disk since it was read, nothing applied: {}", why.join("; ")),
            ApplyError::Failed { done, op, error } => write!(f, "{op} failed after {done} operations: {error}"),
        }
    }
}

impl std::error::Error for ApplyError {}

/// Checks every source still is what the snapshot saw and every target is free.
pub fn precheck(plan: &Plan, snapshot: &Snapshot) -> Result<(), ApplyError> {
    let mut problems = Vec::new();
    let mut vacated = BTreeSet::new();
    for op in &plan.ops {
        let (id, source) = match op {
            Op::Delete { id, path, .. } => (*id, path),
            Op::Move { id, from, .. } => (*id, from),
            _ => continue,
        };
        vacated.insert(source.clone());
        if let Some(entry) = snapshot.entry(id) {
            match Stamp::of(source) {
                Ok(stamp) if stamp == entry.stamp => {}
                Ok(_) => problems.push(format!("{} was replaced", source.display())),
                Err(e) => problems.push(format!("{}: {e}", source.display())),
            }
        }
    }
    for op in &plan.ops {
        match op {
            Op::Copy { id, .. } => {
                if let Some(entry) = snapshot.entry(*id) {
                    if Stamp::of(&entry.path()).ok() != Some(entry.stamp) {
                        problems.push(format!("{} changed", entry.path().display()));
                    }
                }
            }
            _ => {}
        }
        let target = match op {
            Op::Move { to, .. } | Op::Copy { to, .. } | Op::CreateFile { path: to } | Op::CreateDir { path: to } => to,
            Op::Delete { .. } => continue,
        };
        if !vacated.contains(target) && fs::symlink_metadata(target).is_ok() {
            let is_dir = fs::symlink_metadata(target).map(|m| m.is_dir()).unwrap_or(false);
            if !(matches!(op, Op::CreateDir { .. }) && is_dir) {
                problems.push(format!("{} already exists", target.display()));
            }
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(ApplyError::Stale(problems)) }
}

/// Runs a plan. Returns the number of operations done.
pub fn apply(plan: &Plan, snapshot: &Snapshot, trash: &mut dyn Trash) -> Result<usize, ApplyError> {
    precheck(plan, snapshot)?;
    let mut done = 0;
    let fail = |done: usize, op: &Op, error: io::Error| ApplyError::Failed { done, op: op.to_string(), error };

    for op in &plan.ops {
        if let Op::Delete { path, .. } = op {
            trash.trash(path).map_err(|e| fail(done, op, e))?;
            done += 1;
        }
    }

    // Moves in two phases: every source to a temporary name beside it, then every temporary to its
    // target. Swaps and cycles need no special case.
    let moves: Vec<&Op> = plan.ops.iter().filter(|op| matches!(op, Op::Move { .. })).collect();
    let mut staged = Vec::new();
    for (n, op) in moves.iter().enumerate() {
        let Op::Move { from, to, .. } = op else { unreachable!() };
        let temp = from.with_file_name(format!(".oilfm-{}-{n}", std::process::id()));
        fs::rename(from, &temp).map_err(|e| fail(done, op, e))?;
        staged.push((temp, to, *op));
    }
    for (temp, to, op) in staged {
        rename_or_copy(&temp, to).map_err(|e| fail(done, op, e))?;
        done += 1;
    }

    for op in &plan.ops {
        let result = match op {
            Op::Copy { from, to, .. } => copy_tree(from, to),
            Op::CreateDir { path } => fs::create_dir_all(path),
            Op::CreateFile { path } => path
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::OpenOptions::new().write(true).create_new(true).open(path).map(drop)),
            _ => continue,
        };
        result.map_err(|e| fail(done, op, e))?;
        done += 1;
    }
    Ok(done)
}

/// `rename`, falling back to copy and remove across file systems.
pub fn rename_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV
            copy_tree(from, to)?;
            if fs::symlink_metadata(from)?.is_dir() { fs::remove_dir_all(from) } else { fs::remove_file(from) }
        }
        other => other,
    }
}

/// Copies a file, symlink or directory tree. Refuses to overwrite.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    match Kind::of(&meta) {
        Kind::Link => symlink(fs::read_link(from)?, to),
        Kind::File => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display())));
            }
            fs::copy(from, to).map(drop)
        }
        Kind::Dir => {
            fs::create_dir(to)?;
            fs::set_permissions(to, meta.permissions())?;
            for item in fs::read_dir(from)? {
                let item = item?;
                copy_tree(&item.path(), &to.join(item.file_name()))?;
            }
            Ok(())
        }
    }
}
