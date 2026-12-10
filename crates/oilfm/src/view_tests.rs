//! The window end to end, headless: keystrokes through GPUI's dispatch into a real view,
//! files out on disk. Run with `scripts/cargo test -p oilfm --features ui-tests`.

use std::fs;
use std::path::{Path, PathBuf};

use gpui::{TestApp, TestAppWindow};
use oilfm_core::exec::DirTrash;
use oilfm_core::session::Session;
use oilfm_core::buffer::split_id;

use super::{FileManager, Panel, RED, protect};

struct Fm {
    _app: TestApp,
    window: TestAppWindow<FileManager>,
    _tmp: tempfile::TempDir,
    root: PathBuf,
    trash: PathBuf,
}

fn mount(files: &[&str], dirs: &[&str]) -> Fm {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("r");
    fs::create_dir(&root).unwrap();
    for d in dirs {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    for f in files {
        fs::write(root.join(f), f).unwrap();
    }
    let root = root.canonicalize().unwrap();
    let trash = tmp.path().join("trash");
    let mut app = TestApp::new();
    let session = Session::new(&root, false).unwrap();
    let t = trash.clone();
    let window = app.open_window(move |window, cx| {
        FileManager::new(session, Box::new(DirTrash::new(t)), "monospace".into(), None, window, cx)
    });
    let mut fm = Fm { _app: app, window, _tmp: tmp, root, trash };
    // Draw once so the focused element is in the dispatch tree.
    fm.window.draw();
    fm
}

impl Fm {
    /// Types `keys`, one keystroke per char.
    fn keys(&mut self, keys: &str) {
        for c in keys.chars() {
            self.window.simulate_keystroke(&c.to_string());
        }
    }

    fn named(&mut self, key: &str) {
        self.window.simulate_keystroke(key);
    }

    fn escape(&mut self) {
        self.named("escape");
    }

    fn enter(&mut self) {
        self.named("enter");
    }

    fn read<R>(&self, f: impl FnOnce(&FileManager) -> R) -> R {
        self.window.read(|fm, _| f(fm))
    }

    /// The buffer with the id prefixes taken off, as the user reads it.
    fn names(&self) -> Vec<String> {
        self.read(|fm| fm.editor.lines().iter().map(|l| split_id(l).1.to_owned()).collect())
    }

    fn line(&self) -> String {
        self.read(|fm| fm.editor.lines()[fm.editor.cursor().0].clone())
    }

    fn panel(&self) -> Option<Panel> {
        self.read(|fm| fm.panel.clone())
    }

    fn echo(&self) -> String {
        self.read(|fm| fm.echo.clone())
    }

    fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }

    fn trashed(&self) -> usize {
        fs::read_dir(&self.trash).map(|d| d.count()).unwrap_or(0)
    }
}

fn root_names(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[test]
fn rename_move_across_directories_then_confirm() {
    let mut fm = mount(&["a", "b"], &["sub"]);
    assert_eq!(fm.names(), ["sub/", "a", "b"]);
    fm.keys("j");
    assert!(fm.line().ends_with(" a"));
    fm.keys("A2");
    fm.escape();
    assert_eq!(fm.names(), ["sub/", "a2", "b"]);
    // Cut b, go into sub, paste it there: a move.
    fm.keys("jdd");
    fm.keys("gg");
    fm.enter();
    assert!(fm.names().iter().all(String::is_empty), "sub is empty: {:?}", fm.names());
    fm.keys("P");
    assert_eq!(fm.names().iter().filter(|n| !n.is_empty()).collect::<Vec<_>>(), ["b"]);
    // `-` returns with the edits of both buffers kept.
    fm.keys("-");
    assert_eq!(fm.names(), ["sub/", "a2"]);
    fm.keys(":w");
    fm.enter();
    let panel = fm.panel().expect("a confirmation");
    assert!(panel.confirms);
    assert_eq!(panel.title, "Apply 1 move, 1 rename?");
    // Nothing happens before the answer.
    assert!(fm.exists("a") && fm.exists("b"));
    fm.keys("y");
    assert!(fm.panel().is_none());
    assert_eq!(root_names(&fm.root), ["a2", "sub"]);
    assert_eq!(root_names(&fm.root.join("sub")), ["b"]);
    assert_eq!(fs::read_to_string(fm.root.join("sub/b")).unwrap(), "b");
    assert_eq!(fm.trashed(), 0);
    assert_eq!(fm.names(), ["sub/", "a2"]);
}

#[test]
fn delete_waits_for_yes_and_goes_to_the_trash() {
    let mut fm = mount(&["keep", "gone"], &[]);
    // Lines are sorted: gone, keep.
    fm.keys("dd");
    fm.keys(":w");
    fm.enter();
    let panel = fm.panel().unwrap();
    assert_eq!(panel.lines.len(), 1);
    assert_eq!(panel.lines[0].1, RED);
    assert!(panel.lines[0].0.starts_with("DELETE ") && panel.lines[0].0.ends_with("/gone"), "{:?}", panel.lines);
    fm.keys("n");
    assert!(fm.exists("gone"), "cancel changes nothing");
    assert_eq!(fm.trashed(), 0);
    fm.keys(":w");
    fm.enter();
    fm.keys("y");
    assert!(!fm.exists("gone"));
    assert!(fm.exists("keep"));
    assert_eq!(fm.trashed(), 1);
}

#[test]
fn new_lines_create_files_and_directories() {
    let mut fm = mount(&[], &[]);
    fm.keys("inew.txt");
    fm.escape();
    fm.keys("odir/inner/");
    fm.escape();
    fm.keys(":w");
    fm.enter();
    assert_eq!(fm.panel().unwrap().title, "Apply 2 create?");
    fm.enter();
    assert!(fm.root.join("new.txt").is_file());
    assert!(fm.root.join("dir/inner").is_dir());
}

#[test]
fn an_invalid_edit_is_refused_with_the_reason() {
    let mut fm = mount(&["a", "b"], &[]);
    // Rename b to a: a duplicate.
    fm.keys("jA");
    fm.named("backspace");
    fm.keys("a");
    fm.escape();
    fm.keys(":w");
    fm.enter();
    let panel = fm.panel().unwrap();
    assert!(!panel.confirms);
    assert!(panel.lines[0].0.contains("also on line"), "{:?}", panel.lines);
    fm.keys("y");
    assert!(fm.exists("a") && fm.exists("b"));
}

#[test]
fn preview_follows_the_cursor_and_hidden_toggle_waits_for_a_save() {
    let mut fm = mount(&["one", "two", ".dot"], &["sub"]);
    fs::write(fm.root.join("sub/inner"), "").unwrap();
    // Re-read so sub's preview sees the new file.
    fm.keys("gR");
    assert_eq!(fm.read(|f| f.preview_lines().to_vec()), ["inner"]);
    fm.keys("j");
    assert_eq!(fm.read(|f| f.preview_lines().to_vec()), ["one"]);
    fm.keys("g.");
    assert!(fm.names().contains(&".dot".to_owned()));
    fm.keys("dd");
    fm.keys("g.");
    assert!(fm.echo().contains("save or discard"), "{}", fm.echo());
}

#[test]
fn a_drop_is_confirmed_then_copied_in() {
    let mut fm = mount(&["here"], &[]);
    let outside = fm.root.parent().unwrap().join("from-chrome.png");
    fs::write(&outside, "png").unwrap();
    let o = outside.clone();
    fm.window.update(move |f, _, _| f.drop_paths(&[o]));
    let panel = fm.panel().unwrap();
    assert_eq!(panel.title, "Apply 1 copy?");
    assert!(!fm.exists("from-chrome.png"));
    fm.keys("y");
    assert!(fm.exists("from-chrome.png"));
    assert!(outside.exists());
    assert_eq!(fm.names(), ["from-chrome.png", "here"]);
}

#[test]
fn l_enters_the_folder_and_h_returns_to_it() {
    let mut fm = mount(&["a", "z"], &["one", "two"]);
    assert_eq!(fm.names(), ["one/", "two/", "a", "z"]);
    fm.keys("jl");
    assert!(fm.read(|f| f.session.current.ends_with("two")));
    fm.keys("Ahl");
    fm.escape();
    assert_eq!(fm.names(), ["hl"], "insert mode types h and l");
    fm.keys("ddh");
    assert_eq!(fm.read(|f| f.session.current.clone()), fm.root);
    assert!(fm.line().ends_with(" two/"), "the cursor is on the folder left: {}", fm.line());
}

#[test]
fn the_cursor_never_enters_the_id() {
    let mut fm = mount(&["file"], &[]);
    fm.keys("0");
    let line = fm.line();
    let col = fm.read(|f| f.editor.cursor().1);
    assert_eq!(col, protect(&line));
    fm.keys("Ix");
    fm.escape();
    assert_eq!(fm.names(), ["xfile"]);
}

#[test]
fn a_drag_carries_the_selection_or_the_row_and_skips_unsaved_lines() {
    let mut fm = mount(&["a", "b", "c"], &[]);
    let root = fm.root.clone();
    assert_eq!(fm.read(|f| f.drag_paths(1)), [root.join("b")]);
    fm.keys("Vj");
    assert_eq!(fm.read(|f| f.drag_paths(0)), [root.join("a"), root.join("b")]);
    // A row outside the selection drags alone.
    assert_eq!(fm.read(|f| f.drag_paths(2)), [root.join("c")]);
    fm.escape();
    fm.keys("Gonew");
    fm.escape();
    assert!(fm.read(|f| f.drag_paths(3)).is_empty());
}

#[test]
fn gy_copies_the_full_path_under_the_cursor() {
    let mut fm = mount(&["a", "b"], &["sub"]);
    fm.keys("jj");
    assert!(fm.line().ends_with(" b"));
    fm.keys("gy");
    let want = fm.root.join("b").display().to_string();
    let got = fm._app.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(got.as_deref(), Some(want.as_str()));
    assert!(fm.echo().starts_with(&format!("copied {want}")), "{}", fm.echo());
    // A directory copies its own path, not the listing's.
    fm.keys("gg");
    fm.keys("gy");
    let want = fm.root.join("sub").display().to_string();
    assert_eq!(fm._app.read_from_clipboard().and_then(|c| c.text()).as_deref(), Some(want.as_str()));
}
