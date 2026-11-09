//! Property tests for the planner and executor.
//!
//! 1. Applying a planned diff produces exactly the edited listing (contents included).
//! 2. Everything the executor deletes is in the confirmation's delete list, and every listed
//!    delete is an entry that was shown and is now in no buffer. Nothing else disappears.
//! 3. A plan the disk no longer matches touches nothing.

use oilfm_core::buffer::{self, Line};
use oilfm_core::exec::{self, ApplyError, DirTrash};
use oilfm_core::listing::{Kind, Snapshot};
use oilfm_core::plan::{self, Op};
use proptest::prelude::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// A file tree as data: relative path to node.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    File(String),
    Dir(BTreeMap<String, Node>),
}

fn dump(path: &Path) -> Node {
    let meta = fs::symlink_metadata(path).unwrap();
    if meta.is_dir() {
        let mut children = BTreeMap::new();
        for item in fs::read_dir(path).unwrap() {
            let item = item.unwrap();
            children.insert(item.file_name().into_string().unwrap(), dump(&item.path()));
        }
        Node::Dir(children)
    } else {
        Node::File(fs::read_to_string(path).unwrap())
    }
}

fn write_tree(path: &Path, node: &Node) {
    match node {
        Node::File(content) => fs::write(path, content).unwrap(),
        Node::Dir(children) => {
            fs::create_dir_all(path).unwrap();
            for (name, child) in children {
                write_tree(&path.join(name), child);
            }
        }
    }
}

const NAMES: &[&str] = &["a", "b", "c", "d", "e", ".h", ".i"];
const NEW_NAMES: &[&str] = &["a", "b", "c", "n", "m", ".h", "x/y", "x/z", "q/"];

/// A root with up to two sub directories, each with a few files of unique content.
fn tree() -> impl Strategy<Value = Node> {
    let files = proptest::sample::subsequence(NAMES.to_vec(), 0..=5);
    (files.clone(), proptest::option::of(files.clone()), proptest::option::of(files)).prop_map(|(root, s0, s1)| {
        let mut counter = 0;
        let mut dir = |names: Vec<&str>, prefix: &str| {
            let mut children = BTreeMap::new();
            for name in names {
                counter += 1;
                children.insert(name.to_owned(), Node::File(format!("{prefix}{name}#{counter}")));
            }
            children
        };
        let mut top = dir(root, "");
        for (name, sub) in [("s0", s0), ("s1", s1)] {
            if let Some(names) = sub {
                top.insert(name.to_owned(), Node::Dir(dir(names, name)));
            }
        }
        Node::Dir(top)
    })
}

/// An edit to the buffers, by index (taken modulo the current sizes).
#[derive(Clone, Debug)]
enum Edit {
    Rename(usize, usize, usize),
    Delete(usize, usize),
    Create(usize, usize),
    Copy(usize, usize, usize),
    Cut(usize, usize, usize),
}

fn edit() -> impl Strategy<Value = Edit> {
    prop_oneof![
        (any::<usize>(), any::<usize>(), any::<usize>()).prop_map(|(d, l, n)| Edit::Rename(d, l, n)),
        (any::<usize>(), any::<usize>()).prop_map(|(d, l)| Edit::Delete(d, l)),
        (any::<usize>(), any::<usize>()).prop_map(|(d, n)| Edit::Create(d, n)),
        (any::<usize>(), any::<usize>(), any::<usize>()).prop_map(|(d, l, t)| Edit::Copy(d, l, t)),
        (any::<usize>(), any::<usize>(), any::<usize>()).prop_map(|(d, l, t)| Edit::Cut(d, l, t)),
    ]
}

fn line_text(line: &Line) -> String {
    let name = if line.dir { format!("{}/", line.name) } else { line.name.clone() };
    match line.id {
        Some(id) => format!("/{id:03} {name}"),
        None => name,
    }
}

/// Applies edits to text buffers the way a user would: by changing lines.
fn edit_buffers(buffers: &mut [(PathBuf, Vec<String>)], edits: &[Edit]) {
    let n = buffers.len();
    for e in edits {
        match *e {
            Edit::Rename(d, l, name) => {
                let lines = &mut buffers[d % n].1;
                if lines.is_empty() { continue }
                let l = l % lines.len();
                let (id, rest) = buffer::split_id(&lines[l]);
                let dir = rest.ends_with('/');
                let mut new = NEW_NAMES[name % NEW_NAMES.len()].trim_end_matches('/').replace('/', "_");
                if dir { new.push('/') }
                lines[l] = match id { Some(id) => format!("/{id:03} {new}"), None => new };
            }
            Edit::Delete(d, l) => {
                let lines = &mut buffers[d % n].1;
                if lines.is_empty() { continue }
                let l = l % lines.len();
                lines.remove(l);
            }
            Edit::Create(d, name) => buffers[d % n].1.push(NEW_NAMES[name % NEW_NAMES.len()].to_owned()),
            Edit::Copy(d, l, t) | Edit::Cut(d, l, t) => {
                let lines = &mut buffers[d % n].1;
                if lines.is_empty() { continue }
                let l = l % lines.len();
                let text = if matches!(e, Edit::Cut(..)) { lines.remove(l) } else { lines[l].clone() };
                buffers[t % n].1.push(text);
            }
        }
    }
}

/// What the tree should look like after applying the buffers.
fn expected(snapshot: &Snapshot, original: &Node, root: &Path, buffers: &BTreeMap<PathBuf, Vec<Line>>, dir: &Path) -> Node {
    let rel = |p: &Path| -> Node {
        let mut node = original;
        for part in p.strip_prefix(root).unwrap().components() {
            let Node::Dir(children) = node else { panic!() };
            node = &children[part.as_os_str().to_str().unwrap()];
        }
        node.clone()
    };
    let Node::Dir(before) = rel(dir) else { panic!() };
    let mut out = BTreeMap::new();
    for name in &snapshot.dirs[dir].hidden {
        out.insert(name.clone(), before[name].clone());
    }
    let mut primaries: BTreeMap<u64, bool> = BTreeMap::new();
    for line in &buffers[dir] {
        match line.id {
            Some(id) => {
                let entry = snapshot.entry(id).unwrap();
                // The first line with the id in its home dir (or anywhere) is the original.
                let home_has = buffers[&entry.dir].iter().any(|l| l.id == Some(id));
                let primary = !primaries.contains_key(&id) && (entry.dir == dir || !home_has)
                    && first_occurrence(buffers, id, &entry.dir, &entry.name) == Some((dir.to_owned(), line.number));
                primaries.insert(id, true);
                let node = if primary && entry.kind == Kind::Dir && buffers.contains_key(&entry.path()) {
                    expected(snapshot, original, root, buffers, &entry.path())
                } else {
                    rel(&entry.path())
                };
                out.insert(line.name.clone(), node);
            }
            None => {
                let mut parts: Vec<&str> = line.name.split('/').collect();
                let leaf = parts.pop().unwrap();
                let mut map = &mut out;
                for part in parts {
                    let node = map.entry(part.to_owned()).or_insert_with(|| Node::Dir(BTreeMap::new()));
                    let Node::Dir(children) = node else { panic!() };
                    map = children;
                }
                let node = if line.dir { Node::Dir(BTreeMap::new()) } else { Node::File(String::new()) };
                map.entry(leaf.to_owned()).or_insert(node);
            }
        }
    }
    Node::Dir(out)
}

/// Which line the planner treats as the original of an id: one keeping its name at home, else the
/// first at home, else the first anywhere.
fn first_occurrence(buffers: &BTreeMap<PathBuf, Vec<Line>>, id: u64, home: &Path, name: &str) -> Option<(PathBuf, usize)> {
    let all: Vec<(PathBuf, &Line)> = buffers.iter().flat_map(|(d, ls)| ls.iter().filter(move |l| l.id == Some(id)).map(move |l| (d.clone(), l))).collect();
    all.iter().find(|(d, l)| d == home && l.name == name)
        .or_else(|| all.iter().find(|(d, _)| d == home))
        .or_else(|| all.first())
        .map(|(d, l)| (d.clone(), l.number))
}

struct Case {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    trash: PathBuf,
    snapshot: Snapshot,
    buffers: BTreeMap<PathBuf, Vec<Line>>,
}

fn setup(original: &Node, show_hidden: bool, edits: &[Edit]) -> Case {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write_tree(&root, original);
    let mut snapshot = Snapshot::new();
    let root = snapshot.read_dir(&root, show_hidden).unwrap();
    let trash = root.parent().unwrap().join("trash");
    let mut dirs = vec![root.clone()];
    for sub in ["s0", "s1"] {
        if root.join(sub).is_dir() {
            dirs.push(snapshot.read_dir(&root.join(sub), show_hidden).unwrap());
        }
    }
    let mut texts: Vec<(PathBuf, Vec<String>)> = dirs
        .iter()
        .map(|d| (d.clone(), buffer::render(&snapshot, d).lines().map(str::to_owned).collect()))
        .collect();
    edit_buffers(&mut texts, edits);
    let buffers = texts.into_iter().map(|(d, ls)| (d, buffer::parse(&ls.join("\n")))).collect();
    Case { _tmp: tmp, root, trash, snapshot, buffers }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

    #[test]
    fn applying_a_plan_produces_the_edited_listing(
        original in tree(),
        show_hidden in any::<bool>(),
        edits in proptest::collection::vec(edit(), 0..6),
    ) {
        let case = setup(&original, show_hidden, &edits);
        let planned = plan::plan(&case.snapshot, &case.buffers);
        if std::env::var_os("OILFM_STATS").is_some() {
            eprintln!("STAT {}", match &planned { Ok(p) if p.is_empty() => "empty".to_owned(), Ok(p) => plan::summary(p), Err(_) => "refused".to_owned() });
        }
        let Ok(plan) = planned else {
            // Refused: the planner is pure, so the disk is as it was.
            prop_assert_eq!(dump(&case.root), original);
            return Ok(());
        };
        let want = expected(&case.snapshot, &original, &case.root, &case.buffers, &case.root);
        exec::apply(&plan, &case.snapshot, &mut DirTrash::new(&case.trash)).unwrap();
        prop_assert_eq!(dump(&case.root), want, "plan: {:#?}", plan.ops);

        // Deletes: confirmed ones only, each a shown entry absent from every buffer.
        let listed: Vec<u64> = case.buffers.values().flatten().filter_map(|l| l.id).collect();
        let mut deleted = 0;
        for op in &plan.ops {
            if let Op::Delete { id, path, .. } = op {
                deleted += 1;
                let entry = case.snapshot.entry(*id).unwrap();
                prop_assert_eq!(&entry.path(), path);
                prop_assert!(case.snapshot.dirs[&entry.dir].shown.contains(id));
                prop_assert!(!listed.contains(id));
            }
        }
        let trashed = fs::read_dir(&case.trash).map(|r| r.count()).unwrap_or(0);
        prop_assert_eq!(trashed, deleted);
        // Nothing appeared or vanished beside the root and the trash.
        let siblings = fs::read_dir(case.root.parent().unwrap()).unwrap().count();
        prop_assert_eq!(siblings, if deleted > 0 { 2 } else { 1 });
    }

    #[test]
    fn a_stale_plan_touches_nothing(
        original in tree(),
        edits in proptest::collection::vec(edit(), 1..6),
        victim in any::<usize>(),
    ) {
        let case = setup(&original, true, &edits);
        let Ok(plan) = plan::plan(&case.snapshot, &case.buffers) else { return Ok(()) };
        // Someone else replaces an entry the plan acts on, or takes a name it needs.
        let touched: Vec<PathBuf> = plan.ops.iter().map(|op| match op {
            Op::Delete { path, .. } | Op::Move { from: path, .. } => path.clone(),
            Op::Copy { to, .. } | Op::CreateFile { path: to } | Op::CreateDir { path: to } => to.clone(),
        }).collect();
        if touched.is_empty() { return Ok(()) }
        let target = &touched[victim % touched.len()];
        if !target.parent().map_or(false, Path::exists) { return Ok(()) }
        if target.exists() {
            if target.is_dir() { fs::remove_dir_all(target).unwrap() } else { fs::remove_file(target).unwrap() }
        }
        fs::write(target, "intruder").unwrap();
        let before = dump(&case.root);
        match exec::apply(&plan, &case.snapshot, &mut DirTrash::new(&case.trash)) {
            Err(ApplyError::Stale(_)) => {
                prop_assert_eq!(dump(&case.root), before);
                prop_assert!(!case.trash.exists());
            }
            other => prop_assert!(false, "expected a stale plan, got {:?}", other),
        }
    }
}

#[test]
fn swap_and_cycle_are_planned_and_applied() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    fs::create_dir(&root).unwrap();
    for n in ["a", "b", "c"] {
        fs::write(root.join(n), n).unwrap();
    }
    let mut snapshot = Snapshot::new();
    let root = snapshot.read_dir(&root, false).unwrap();
    let text: String = buffer::render(&snapshot, &root)
        .lines()
        .map(|l| {
            let (id, name) = buffer::split_id(l);
            let to = match name { "a" => "b", "b" => "c", _ => "a" };
            format!("/{:03} {to}\n", id.unwrap())
        })
        .collect();
    let buffers = BTreeMap::from([(root.clone(), buffer::parse(&text))]);
    let plan = plan::plan(&snapshot, &buffers).unwrap();
    assert_eq!(plan.ops.len(), 3, "{}", plan::summary(&plan));
    exec::apply(&plan, &snapshot, &mut DirTrash::new(tmp.path().join("t"))).unwrap();
    assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "a");
    assert_eq!(fs::read_to_string(root.join("c")).unwrap(), "b");
    assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "c");
}

#[test]
fn refusals() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    fs::create_dir_all(root.join("d")).unwrap();
    fs::write(root.join("f"), "").unwrap();
    fs::write(root.join(".hidden"), "").unwrap();
    let mut snapshot = Snapshot::new();
    let root = snapshot.read_dir(&root, false).unwrap();
    let base = buffer::render(&snapshot, &root);
    for (edit, why) in [
        (format!("{base}f\n"), "also on line"),
        (format!("{base}.hidden\n"), "hidden"),
        (format!("{base}..\n"), "not a usable name"),
        (base.replace(" d/", " d"), "between file and directory"),
        (base.replace(" f", " x/y"), "contains '/'"),
        (format!("{base}/999 ghost\n"), "unknown entry id"),
    ] {
        let buffers = BTreeMap::from([(root.clone(), buffer::parse(&edit))]);
        let errors = plan::plan(&snapshot, &buffers).unwrap_err();
        assert!(errors.iter().any(|e| e.message.contains(why)), "{edit:?}: {errors:?}");
    }
    // Unchanged text plans nothing.
    let buffers = BTreeMap::from([(root.clone(), buffer::parse(&base))]);
    assert!(plan::plan(&snapshot, &buffers).unwrap().is_empty());
}
