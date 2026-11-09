//! A session: the directories visited in one window, their edited buffers, and saving them.
//!
//! The GUI holds one of these and only moves text in and out of it, so everything that decides
//! what happens to files is here and testable without a window.

use crate::buffer::{self, Line};
use crate::exec::{self, ApplyError, Trash};
use crate::listing::{Kind, Snapshot};
use crate::plan::{self, Plan, PlanError};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

pub struct Session {
    pub snapshot: Snapshot,
    /// The text of every visited directory's buffer, edited or not.
    texts: BTreeMap<PathBuf, String>,
    /// The line the cursor was on when each directory was left.
    cursors: BTreeMap<PathBuf, usize>,
    pub current: PathBuf,
    pub start: PathBuf,
    pub show_hidden: bool,
}

/// What a buffer line points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub kind: Option<Kind>,
    /// Whether it exists on disk yet (a new line does not).
    pub exists: bool,
}

impl Session {
    pub fn new(start: &Path, show_hidden: bool) -> io::Result<Session> {
        let mut snapshot = Snapshot::new();
        let start = snapshot.read_dir(start, show_hidden)?;
        let text = buffer::render(&snapshot, &start);
        Ok(Session {
            snapshot,
            texts: BTreeMap::from([(start.clone(), text)]),
            cursors: BTreeMap::new(),
            current: start.clone(),
            start,
            show_hidden,
        })
    }

    /// The current directory's buffer text.
    pub fn text(&self) -> &str {
        &self.texts[&self.current]
    }

    /// Records the editor's text and cursor line for the current directory.
    pub fn stash(&mut self, text: String, cursor_line: usize) {
        self.texts.insert(self.current.clone(), text);
        self.cursors.insert(self.current.clone(), cursor_line);
    }

    /// The line the cursor was on when the current directory was last left.
    pub fn cursor(&self) -> usize {
        self.cursors.get(&self.current).copied().unwrap_or(0)
    }

    fn parsed(&self) -> BTreeMap<PathBuf, Vec<Line>> {
        self.texts.iter().map(|(d, t)| (d.clone(), buffer::parse(t))).collect()
    }

    /// Whether any visited buffer differs from the disk as read.
    pub fn is_modified(&self) -> bool {
        self.parsed().iter().any(|(d, lines)| plan::changed(&self.snapshot, d, lines))
    }

    /// Whether the current buffer differs from the disk as read.
    pub fn current_modified(&self) -> bool {
        plan::changed(&self.snapshot, &self.current, &buffer::parse(self.text()))
    }

    /// Goes to `dir`. A directory already visited keeps its buffer; while nothing is edited, it is
    /// read again so the listing is fresh. (Re-reading with edits pending would renumber entries
    /// that edited lines refer to.)
    pub fn navigate(&mut self, dir: &Path) -> io::Result<()> {
        let fresh = !self.is_modified();
        let known = std::fs::canonicalize(dir).ok().filter(|d| self.texts.contains_key(d));
        let dir = match known {
            Some(d) if !fresh => d,
            _ => {
                if fresh {
                    // Nothing is pending: forget everything, so ids never outlive their listing.
                    self.snapshot = self.snapshot.fresh();
                    self.texts.clear();
                }
                let d = self.snapshot.read_dir(dir, self.show_hidden)?;
                let text = buffer::render(&self.snapshot, &d);
                self.texts.insert(d.clone(), text);
                d
            }
        };
        self.current = dir;
        Ok(())
    }

    /// Goes to the parent; returns the name of the directory left, to put the cursor on it.
    pub fn parent(&mut self) -> io::Result<Option<String>> {
        let Some(parent) = self.current.parent().map(Path::to_owned) else { return Ok(None) };
        let child = self.current.file_name().map(|n| n.to_string_lossy().into_owned());
        self.navigate(&parent)?;
        Ok(child)
    }

    /// The 0-based line in the current buffer naming `name`, if any.
    pub fn line_of(&self, name: &str) -> Option<usize> {
        self.text().lines().position(|l| {
            let (_, rest) = buffer::split_id(l);
            rest.trim_end_matches('/') == name
        })
    }

    /// What a line of the current buffer points at.
    pub fn target(&self, line: &str) -> Option<Target> {
        let (id, rest) = buffer::split_id(line);
        if rest.trim().is_empty() {
            return None;
        }
        if let Some(entry) = id.and_then(|id| self.snapshot.entry(id)) {
            return Some(Target { path: entry.path(), kind: Some(entry.kind), exists: true });
        }
        let path = self.current.join(rest.trim().trim_end_matches('/'));
        let meta = std::fs::metadata(&path).ok();
        Some(Target {
            kind: meta.as_ref().map(|m| if m.is_dir() { Kind::Dir } else { Kind::File }),
            exists: meta.is_some(),
            path,
        })
    }

    /// Shows or hides dot files. Refused while edits are pending, since it reads the listing again.
    pub fn set_hidden(&mut self, show: bool) -> Result<(), String> {
        if self.is_modified() {
            return Err("save or discard edits before toggling hidden files".into());
        }
        self.show_hidden = show;
        let current = self.current.clone();
        self.navigate(&current).map_err(|e| e.to_string())
    }

    /// The operations saving would run.
    pub fn plan(&self) -> Result<Plan, Vec<PlanError>> {
        plan::plan(&self.snapshot, &self.parsed())
    }

    /// Plans copying files dropped from another application into the current directory.
    ///
    /// Refused while edits are pending, since applying reads the listing again. A name that is
    /// already taken is refused rather than overwritten or renamed.
    pub fn plan_drop(&self, paths: &[PathBuf]) -> Result<Plan, Vec<String>> {
        if self.is_modified() {
            return Err(vec!["save or discard edits before dropping files in".into()]);
        }
        let mut problems = Vec::new();
        let mut ops = Vec::new();
        let mut names = std::collections::BTreeSet::new();
        for from in paths {
            let Some(name) = from.file_name() else {
                problems.push(format!("{}: no file name", from.display()));
                continue;
            };
            let to = self.current.join(name);
            let Ok(meta) = std::fs::symlink_metadata(from) else {
                problems.push(format!("{}: not found", from.display()));
                continue;
            };
            if from.parent() == Some(self.current.as_path()) {
                continue; // dropped onto its own directory
            }
            if std::fs::symlink_metadata(&to).is_ok() || !names.insert(name.to_owned()) {
                problems.push(format!("{} already exists", to.display()));
                continue;
            }
            let kind = Kind::of(&meta);
            if kind == Kind::Dir && self.current.starts_with(from) {
                problems.push(format!("cannot copy {} into itself", from.display()));
                continue;
            }
            // Id 0 names no snapshot entry: a dropped file was never listed here.
            ops.push(plan::Op::Copy { id: 0, from: from.clone(), to, kind });
        }
        if problems.is_empty() { Ok(Plan { ops }) } else { Err(problems) }
    }

    /// Runs a confirmed plan, then reads the current directory fresh.
    pub fn apply(&mut self, plan: &Plan, trash: &mut dyn Trash) -> Result<usize, ApplyError> {
        let result = exec::apply(plan, &self.snapshot, trash);
        if !matches!(result, Err(ApplyError::Stale(_))) {
            self.discard();
        }
        result
    }

    /// Drops every edit and reads the current directory again (falling back to its nearest
    /// existing ancestor, should it have been moved away).
    pub fn discard(&mut self) {
        self.texts.clear();
        self.snapshot = self.snapshot.fresh();
        let mut dir = self.current.clone();
        while !dir.is_dir() {
            match dir.parent() {
                Some(p) => dir = p.to_owned(),
                None => break,
            }
        }
        if self.navigate(&dir).is_err() {
            let _ = self.navigate(Path::new("/"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::DirTrash;
    use std::fs;

    fn tree() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("r");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("f"), "f").unwrap();
        fs::write(root.join(".dot"), "").unwrap();
        (tmp, root)
    }

    #[test]
    fn cut_in_one_dir_and_paste_in_another_is_a_move() {
        let (tmp, root) = tree();
        let mut s = Session::new(&root, false).unwrap();
        let f_line = s.text().lines().find(|l| l.ends_with(" f")).unwrap().to_owned();
        let without: String = s.text().lines().filter(|l| *l != f_line).map(|l| format!("{l}\n")).collect();
        s.stash(without, 0);
        s.navigate(&root.join("sub")).unwrap();
        s.stash(format!("{f_line}\n"), 0);
        let plan = s.plan().unwrap();
        assert_eq!(plan::summary(&plan), "1 move");
        s.apply(&plan, &mut DirTrash::new(tmp.path().join("t"))).unwrap();
        assert_eq!(fs::read_to_string(root.join("sub/f")).unwrap(), "f");
        assert!(!root.join("f").exists());
        assert!(!s.is_modified());
    }

    #[test]
    fn parent_returns_the_child_and_hidden_toggle_waits_for_a_clean_buffer() {
        let (_tmp, root) = tree();
        let mut s = Session::new(&root.join("sub"), false).unwrap();
        assert_eq!(s.parent().unwrap().as_deref(), Some("sub"));
        assert!(s.line_of("sub").is_some());
        assert!(s.line_of(".dot").is_none());
        s.set_hidden(true).unwrap();
        assert!(s.line_of(".dot").is_some());
        let edited = format!("{}new\n", s.text());
        s.stash(edited, 0);
        assert!(s.set_hidden(false).is_err());
        let line = s.text().lines().find(|l| l.ends_with(" sub/")).unwrap().to_owned();
        assert_eq!(s.target(&line).unwrap().path, root.canonicalize().unwrap().join("sub"));
        assert!(!s.target("new").unwrap().exists);
    }

    #[test]
    fn dropped_files_are_copied_in_and_never_overwrite() {
        let (tmp, root) = tree();
        let outside = tmp.path().join("download.pdf");
        fs::write(&outside, "pdf").unwrap();
        fs::write(tmp.path().join("f"), "other f").unwrap();
        let mut s = Session::new(&root, false).unwrap();
        let plan = s.plan_drop(&[outside.clone()]).unwrap();
        assert_eq!(plan::summary(&plan), "1 copy");
        s.apply(&plan, &mut DirTrash::new(tmp.path().join("t"))).unwrap();
        assert_eq!(fs::read_to_string(root.join("download.pdf")).unwrap(), "pdf");
        assert!(outside.exists(), "a drop copies");
        let clash = s.plan_drop(&[tmp.path().join("f")]).unwrap_err();
        assert!(clash[0].contains("already exists"));
        assert_eq!(fs::read_to_string(root.join("f")).unwrap(), "f");
        let edited = format!("{}new\n", s.text());
        s.stash(edited, 0);
        assert!(s.plan_drop(&[outside]).is_err());
    }

    #[test]
    fn a_line_yanked_before_a_reload_never_names_another_entry() {
        let (_tmp, root) = tree();
        let mut s = Session::new(&root, false).unwrap();
        let yanked = s.text().lines().next().unwrap().to_owned();
        s.discard();
        let pasted = format!("{}{yanked}\n", s.text());
        s.stash(pasted, 0);
        let errors = s.plan().unwrap_err();
        assert!(errors[0].message.contains("unknown entry id"), "{errors:?}");
    }
}
