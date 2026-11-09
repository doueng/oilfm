//! The window end to end, headless: keys into a mounted buffer, files out on disk.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use oilfm_core::exec::DirTrash;
use oilfm_core::session::Session;
use zgui::prelude::*;
use zgui::vocab::{Key, NamedKey};
#[allow(unused_imports)]
use zgui_editor::{Editor, EditorHandle, EditorProps};
use zgui_testkit_view::Window;

use super::Ctx;

struct Fm {
    window: Window,
    node: zgui::view::NodeId,
    handle: EditorHandle,
    ctx: Ctx,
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
    let window = Window::open();
    window.place(window.root, 0.0, 0.0, 800.0, 600.0);
    let session = Rc::new(RefCell::new(Session::new(&root, false).unwrap()));
    let taken: Rc<RefCell<Option<EditorHandle>>> = Rc::new(RefCell::new(None));
    let (built, ctx) = {
        let taken = Rc::clone(&taken);
        let trash = trash.clone();
        window.scope.with(|| {
            let ctx = Ctx::new(Rc::clone(&session), Rc::new(RefCell::new(DirTrash::new(trash))));
            let text = session.borrow().text().to_owned();
            let on_ready = ctx.on_ready(None, move |handle| *taken.borrow_mut() = Some(handle));
            let view = view! {
                Editor(text = text, autofocus = false, on_ready = on_ready, on_key = ctx.filter())
            };
            use zgui::view::IntoView;
            let mut built = view.into_view().build(&mut window.cx.cx());
            built.mount(&window.dom_handle, window.root, None);
            (built, ctx)
        })
    };
    std::mem::forget(built);
    window.frame();
    let handle = taken.borrow_mut().take().expect("on_ready ran");
    let node = window
        .dom
        .tree()
        .children(window.root)
        .into_iter()
        .find(|child| !window.dom.tree().is_marker(*child))
        .expect("the editor mounted");
    Fm { window, node, handle, ctx, _tmp: tmp, root, trash }
}

impl Fm {
    fn key(&self, key: Key) {
        self.window.dispatcher().key(self.node, key);
        self.window.frame();
    }

    fn keys(&self, keys: &str) {
        for c in keys.chars() {
            self.key(Key::character(c.to_string()));
        }
    }

    fn escape(&self) {
        self.key(Key::Named(NamedKey::Escape));
    }

    fn enter(&self) {
        self.key(Key::Named(NamedKey::Enter));
    }

    /// The buffer with the id prefixes taken off, as the user reads it.
    fn names(&self) -> Vec<String> {
        self.handle
            .query(|s| s.rope().to_string())
            .lines()
            .map(|l| oilfm_core::buffer::split_id(l).1.to_owned())
            .collect()
    }

    fn line(&self) -> String {
        self.ctx.cursor_line(&self.handle).1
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
    let fm = mount(&["a", "b"], &["sub"]);
    assert_eq!(fm.names(), ["sub/", "a", "b"]);
    // The caret starts past the hidden id, on the name.
    fm.keys("j");
    assert!(fm.line().ends_with(" a"));
    fm.keys("A2");
    fm.escape();
    assert_eq!(fm.names(), ["sub/", "a2", "b"]);
    // Cut b, go into sub, paste it there: a move.
    fm.keys("jdd");
    fm.keys("gg");
    fm.enter();
    assert!(fm.names().iter().all(String::is_empty), "sub is empty");
    fm.keys("P");
    assert_eq!(fm.names().iter().filter(|n| !n.is_empty()).collect::<Vec<_>>(), ["b"]);
    // `-` returns with the edits of both buffers kept.
    fm.keys("-");
    assert_eq!(fm.names(), ["sub/", "a2"]);
    fm.keys(":w");
    fm.enter();
    let panel = fm.ctx.panel().expect("a confirmation");
    assert!(panel.confirms);
    assert_eq!(panel.title, "Apply 1 move, 1 rename?");
    // Nothing happens before the answer.
    assert!(fm.exists("a") && fm.exists("b"));
    fm.keys("y");
    assert!(fm.ctx.panel().is_none());
    assert_eq!(root_names(&fm.root), ["a2", "sub"]);
    assert_eq!(root_names(&fm.root.join("sub")), ["b"]);
    assert_eq!(fs::read_to_string(fm.root.join("sub/b")).unwrap(), "b");
    assert_eq!(fm.trashed(), 0);
    assert_eq!(fm.names(), ["sub/", "a2"]);
}

#[test]
fn delete_waits_for_yes_and_goes_to_the_trash() {
    let fm = mount(&["keep", "gone"], &[]);
    // Lines are sorted: gone, keep.
    fm.keys("dd");
    fm.keys(":w");
    fm.enter();
    let panel = fm.ctx.panel().unwrap();
    assert_eq!(panel.lines.len(), 1);
    assert_eq!(panel.lines[0].1, "delete");
    assert!(panel.lines[0].0.ends_with("/gone"), "{:?}", panel.lines);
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
    let fm = mount(&[], &[]);
    fm.keys("inew.txt");
    fm.escape();
    fm.keys("odir/inner/");
    fm.escape();
    fm.keys(":w");
    fm.enter();
    assert_eq!(fm.ctx.panel().unwrap().title, "Apply 2 create?");
    fm.enter();
    assert!(fm.root.join("new.txt").is_file());
    assert!(fm.root.join("dir/inner").is_dir());
}

#[test]
fn an_invalid_edit_is_refused_with_the_reason() {
    let fm = mount(&["a", "b"], &[]);
    // Rename b to a: a duplicate.
    fm.keys("jA");
    for _ in 0..1 {
        fm.key(Key::Named(NamedKey::Backspace));
    }
    fm.keys("a");
    fm.escape();
    fm.keys(":w");
    fm.enter();
    let panel = fm.ctx.panel().unwrap();
    assert!(!panel.confirms);
    assert!(panel.lines[0].0.contains("also on line"), "{:?}", panel.lines);
    fm.keys("y");
    assert!(fm.exists("a") && fm.exists("b"));
}

#[test]
fn preview_follows_the_caret_and_hidden_toggle_waits_for_a_save() {
    let fm = mount(&["one", "two", ".dot"], &["sub"]);
    fs::write(fm.root.join("sub/inner"), "").unwrap();
    // Re-read so sub's preview sees the new file.
    fm.keys("gR");
    assert_eq!(fm.ctx.preview_lines(), ["inner"]);
    fm.keys("j");
    assert_eq!(fm.ctx.preview_lines(), ["one"]);
    fm.keys("g.");
    assert!(fm.names().contains(&".dot".to_owned()));
    fm.keys("dd");
    fm.keys("g.");
    assert!(fm.ctx.echo().contains("save or discard"), "{}", fm.ctx.echo());
}

#[test]
fn a_drop_is_confirmed_then_copied_in() {
    let fm = mount(&["here"], &[]);
    let outside = fm.root.parent().unwrap().join("from-chrome.png");
    fs::write(&outside, "png").unwrap();
    fm.ctx.drop_paths(&[outside.clone()]);
    let panel = fm.ctx.panel().unwrap();
    assert_eq!(panel.title, "Apply 1 copy?");
    assert!(!fm.exists("from-chrome.png"));
    fm.keys("y");
    assert!(fm.exists("from-chrome.png"));
    assert!(outside.exists());
    assert_eq!(fm.names(), ["from-chrome.png", "here"]);
}

#[test]
fn the_caret_never_enters_the_id() {
    let fm = mount(&["file"], &[]);
    fm.keys("0");
    let col = fm.handle.query(|s| s.selections().primary().head);
    let line = fm.line();
    assert_eq!(&line[col..], "file");
    fm.keys("Ix");
    fm.escape();
    assert_eq!(fm.names(), ["xfile"]);
}
