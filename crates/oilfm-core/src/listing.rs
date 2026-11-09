//! What was on disk when a directory was read: the snapshot every edit is diffed against.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The kind of a directory entry, as `lstat` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Dir,
    File,
    Link,
}

impl Kind {
    pub fn of(meta: &fs::Metadata) -> Kind {
        let t = meta.file_type();
        if t.is_symlink() {
            Kind::Link
        } else if t.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        }
    }
}

/// Identity of an entry on disk, re-checked before a plan acts on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub dev: u64,
    pub ino: u64,
    pub kind: Kind,
}

impl Stamp {
    pub fn of(path: &Path) -> io::Result<Stamp> {
        let meta = fs::symlink_metadata(path)?;
        Ok(Stamp { dev: meta.dev(), ino: meta.ino(), kind: Kind::of(&meta) })
    }
}

/// One entry of a read directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u64,
    pub dir: PathBuf,
    pub name: String,
    pub kind: Kind,
    pub stamp: Stamp,
}

impl Entry {
    pub fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }
}

/// The entries of one directory: those shown in its buffer, and the names that were hidden.
///
/// Hidden entries are never planned against: they are not in the buffer, so their absence from
/// it means nothing. Their names still occupy the directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirSnap {
    pub shown: Vec<u64>,
    pub hidden: BTreeSet<String>,
}

/// Every directory read in a session, with ids that are unique across all of them.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    next_id: u64,
    pub dirs: BTreeMap<PathBuf, DirSnap>,
    pub entries: BTreeMap<u64, Entry>,
}

/// Whether a name is shown when hidden files are off.
pub fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

impl Snapshot {
    pub fn new() -> Snapshot {
        Snapshot { next_id: 1, ..Snapshot::default() }
    }

    /// An empty snapshot whose ids continue after this one's, so a line yanked from an older
    /// listing can never name a different entry of a newer one.
    pub fn fresh(&self) -> Snapshot {
        Snapshot { next_id: self.next_id, ..Snapshot::default() }
    }

    /// Reads `dir` (canonicalized), replacing any earlier read of it. Returns the canonical path.
    pub fn read_dir(&mut self, dir: &Path, show_hidden: bool) -> io::Result<PathBuf> {
        let dir = fs::canonicalize(dir)?;
        let mut found = Vec::new();
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let Ok(name) = item.file_name().into_string() else {
                // A name that is not UTF-8 cannot be edited as text; keep it out of reach.
                continue;
            };
            let meta = fs::symlink_metadata(item.path())?;
            found.push((name, Kind::of(&meta), Stamp { dev: meta.dev(), ino: meta.ino(), kind: Kind::of(&meta) }));
        }
        // Directories first, then names without regard to case, as file managers sort.
        found.sort_by(|a, b| {
            (a.1 != Kind::Dir, a.0.to_lowercase(), &a.0).cmp(&(b.1 != Kind::Dir, b.0.to_lowercase(), &b.0))
        });
        self.forget_dir(&dir);
        let mut snap = DirSnap::default();
        for (name, kind, stamp) in found {
            if !show_hidden && is_hidden(&name) {
                snap.hidden.insert(name);
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            snap.shown.push(id);
            self.entries.insert(id, Entry { id, dir: dir.clone(), name, kind, stamp });
        }
        self.dirs.insert(dir.clone(), snap);
        Ok(dir)
    }

    fn forget_dir(&mut self, dir: &Path) {
        if let Some(old) = self.dirs.remove(dir) {
            for id in old.shown {
                self.entries.remove(&id);
            }
        }
    }

    pub fn entry(&self, id: u64) -> Option<&Entry> {
        self.entries.get(&id)
    }

    /// The shown entries of `dir`, in listing order.
    pub fn shown(&self, dir: &Path) -> Vec<&Entry> {
        self.dirs
            .get(dir)
            .map(|d| d.shown.iter().filter_map(|id| self.entries.get(id)).collect())
            .unwrap_or_default()
    }
}
