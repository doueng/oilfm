//! The window: the buffer, a status line and the confirmation panel, glued to a [`Session`].

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use oilfm_core::buffer::split_id;
use oilfm_core::listing::Kind;
use oilfm_core::plan::{self, Plan};
use oilfm_core::preview::{self, Preview};
use oilfm_core::exec::Trash;
use oilfm_core::session::Session;
use zgui::prelude::*;
use zgui::vocab::{Key, KeyEvent, Modifiers, NamedKey};
#[allow(unused_imports, reason = "the tag names the component and the macro names its props type")]
use zgui_editor::{
    Command, CursorStyle, ScrollCmd, Editor, EditorConfig, EditorHandle, EditorProps, GutterMode, KeyFilter, Motion,
    Selection, StyleSpans, TextStyle,
};

use crate::vim::actions::{self, AppAction, VimAction};
use crate::vim::keymap::{self, Step};
use crate::vim::mode::{Mode, VimState};

const SHEET: &str = zgui::css!(
    ":root {
        display: flex;
        background: #1e1e2e;
        color: #cdd6f4;
        font-family: monospace;
        font-size: 15px;
    }
    .app { flex: 1; min-width: 0; min-height: 0; }
    .header { white-space: nowrap; overflow: hidden; padding: 6px 12px; background: #181825; color: #89b4fa; font-weight: 700; }
    .header__dirty { color: #f9e2af; }
    .body { flex: 1; min-height: 0; }
    .buffer {
        flex: 1;
        padding-left: 8px;
        min-width: 0;
        --editor-selection: rgba(137, 180, 250, 0.3);
        --editor-cursor: #f5e0dc;
        --editor-cursor-text: #1e1e2e;
        --editor-current-line: rgba(88, 91, 112, 0.35);
        --editor-gutter-fg: #6c7086;
        --editor-gutter-current-fg: #f9e2af;
        --oil-id: #45475a;
        --oil-dir: #89b4fa;
        --oil-link: #94e2d5;
        --oil-new: #a6e3a1;
    }
    .preview {
        width: 42%;
        min-width: 0;
        padding: 6px 12px;
        gap: 2px;
        border-left: 1px solid #313244;
        background: #181825;
        overflow: hidden;
    }
    .preview__title { color: #9399b2; padding-bottom: 6px; font-size: 13px; }
    .preview__text { overflow: hidden; }
    .preview__line { color: #a6adc8; font-size: 13px; white-space: pre; }
    .preview__image { width: 100%; height: 70%; object-fit: contain; object-position: top; }
    .statusline { align-items: center; gap: 12px; padding: 4px 10px; background: #181825; font-size: 13px; }
    .statusline__mode { padding: 2px 10px; border-radius: 4px; background: #89b4fa; color: #11111b; font-weight: 700; }
    .statusline__mode[data-mode='INSERT'] { background: #a6e3a1; }
    .statusline__mode[data-mode='VISUAL'], .statusline__mode[data-mode='V-LINE'] { background: #cba6f7; }
    .statusline__fill { flex: 1; }
    .statusline__echo { color: #bac2de; }
    .statusline__cmd { color: #f9e2af; }
    .panel {
        position: absolute;
        left: 10%;
        right: 10%;
        top: 12%;
        max-height: 76%;
        padding: 16px 20px;
        gap: 4px;
        background: #11111b;
        border: 1px solid #585b70;
        border-radius: 8px;
        overflow: hidden;
    }
    .panel__title { font-weight: 700; color: #f9e2af; padding-bottom: 8px; }
    .panel__line { color: #cdd6f4; }
    .panel__line[data-kind='delete'] { color: #f38ba8; font-weight: 700; }
    .panel__line[data-kind='error'] { color: #f38ba8; }
    .panel__hint { color: #6c7086; padding-top: 8px; }"
);

/// What the panel over the buffer is showing.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub title: String,
    /// Each line with the kind it is drawn as.
    pub lines: Vec<(String, &'static str)>,
    pub hint: String,
    /// Whether `y`/Enter applies the pending plan.
    pub confirms: bool,
}

/// Everything the key filter and the view share. Signals are `Copy`; the rest is behind `Rc`.
#[derive(Clone)]
pub struct Ctx {
    pub session: Rc<RefCell<Session>>,
    trash: Rc<RefCell<dyn Trash>>,
    vim: Rc<RefCell<VimState>>,
    plan: Rc<RefCell<Option<Plan>>>,
    quit_after_apply: Rc<RefCell<bool>>,
    last_styled: Rc<RefCell<Option<u64>>>,
    path: RwSignal<String, LocalStorage>,
    dirty: RwSignal<bool, LocalStorage>,
    mode: RwSignal<&'static str, LocalStorage>,
    echo: RwSignal<String, LocalStorage>,
    cmdline: RwSignal<Option<String>, LocalStorage>,
    panel: RwSignal<Option<Panel>, LocalStorage>,
    preview_on: RwSignal<bool, LocalStorage>,
    preview_title: RwSignal<String, LocalStorage>,
    preview_lines: RwSignal<Vec<String>, LocalStorage>,
    preview_image: RwSignal<Option<String>, LocalStorage>,
    previewed: Rc<RefCell<Option<PathBuf>>>,
    handle: Rc<RefCell<Option<EditorHandle>>>,
    windows: Option<Windows>,
    clipboard: Option<Clipboards>,
}

pub fn run(dir: PathBuf, focus: Option<String>) -> Result<(), zgui::Error> {
    let session = match Session::new(&dir, false) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("oilfm: {}: {e}", dir.display());
            std::process::exit(1);
        }
    };
    let session = Rc::new(RefCell::new(session));
    app()
        .with_title("oilfm")
        .with_application_id("oilfm")
        .with_size(900.0, 700.0)
        .with_stylesheet(SHEET)
        .run(move || {
            let ctx = Ctx::new(Rc::clone(&session), Rc::new(RefCell::new(crate::trash::Freedesktop)));
            let text = session.borrow().text().to_owned();
            let filter = ctx.filter();
            let on_ready = ctx.on_ready(focus.clone(), |_| {});
            let drop_ctx = ctx.clone();
            let config = EditorConfig {
                gutter: GutterMode::None,
                cursor_style: CursorStyle::Block,
                scrolloff: 3,
                ..EditorConfig::default()
            };
            let (path, dirty, mode, echo, cmdline, panel) =
                (ctx.path, ctx.dirty, ctx.mode, ctx.echo, ctx.cmdline, ctx.panel);
            let (preview_on, preview_title, preview_lines, preview_image) =
                (ctx.preview_on, ctx.preview_title, ctx.preview_lines, ctx.preview_image);
            view! {
                column(class = "app", on:drop = move |ev| drop_ctx.drop_paths(&ev.paths)) {
                    row(class = "header") {
                        text {{move || path.get()}}
                        text(class = "header__dirty") {{move || if dirty.get() { " [+]" } else { "" }}}
                    }
                    row(class = "body") {
                        Editor(
                            class = "buffer",
                            text = text,
                            config = config,
                            on_key = filter,
                            on_ready = on_ready,
                        )
                        if move || preview_on.get() {
                            column(class = "preview") {
                                text(class = "preview__title") {{move || preview_title.get()}}
                                if move || preview_image.get().is_some() {
                                    image(class = "preview__image", src = move || preview_image.get())
                                } else {
                                    column(class = "preview__text") {
                                        for line in move || preview_lines.get().into_iter().enumerate().collect::<Vec<_>>(),
                                            key = |line: &(usize, String)| line.0 {
                                            text(class = "preview__line") {{line.1.clone()}}
                                        }
                                    }
                                }
                            }
                        }
                    }
                    row(class = "statusline") {
                        box(class = "statusline__mode", attr:data-mode = move || Some(mode.get().to_string())) {
                            text {{move || mode.get().to_string()}}
                        }
                        text(class = "statusline__cmd") {{move || cmdline.get().unwrap_or_default()}}
                        box(class = "statusline__fill") {}
                        text(class = "statusline__echo") {{move || echo.get()}}
                    }
                    if move || panel.get().is_some() {
                        column(class = "panel") {
                            text(class = "panel__title") {{move || panel.get().map(|p| p.title).unwrap_or_default()}}
                            for line in move || panel.get().map(|p| p.lines.into_iter().enumerate().collect::<Vec<_>>()).unwrap_or_default(),
                                key = |line: &(usize, (String, &'static str))| line.0 {
                                text(class = "panel__line", attr:data-kind = Some(line.1.1.to_string())) {{line.1.0.clone()}}
                            }
                            text(class = "panel__hint") {{move || panel.get().map(|p| p.hint).unwrap_or_default()}}
                        }
                    }
                }
            }
        })
}

/// The length in bytes of a line's hidden id prefix (`/012 `), or 0 for a new line.
fn prefix_len(line: &str) -> usize {
    match split_id(line) {
        (Some(_), rest) => line.len() - rest.len(),
        (None, _) => 0,
    }
}

impl Ctx {
    /// Builds the shared state inside a reactive scope. Windows and the clipboard are optional so
    /// a headless test can build one too.
    pub fn new(session: Rc<RefCell<Session>>, trash: Rc<RefCell<dyn Trash>>) -> Ctx {
        Ctx {
            session,
            trash,
            vim: Rc::new(RefCell::new(VimState::new())),
            plan: Rc::new(RefCell::new(None)),
            quit_after_apply: Rc::new(RefCell::new(false)),
            last_styled: Rc::new(RefCell::new(None)),
            path: RwSignal::new_local(String::new()),
            dirty: RwSignal::new_local(false),
            mode: RwSignal::new_local(Mode::Normal.label()),
            echo: RwSignal::new_local(String::from("g? for keys")),
            cmdline: RwSignal::new_local(None),
            panel: RwSignal::new_local(None),
            preview_on: RwSignal::new_local(true),
            preview_title: RwSignal::new_local(String::new()),
            preview_lines: RwSignal::new_local(Vec::new()),
            preview_image: RwSignal::new_local(None),
            previewed: Rc::new(RefCell::new(None)),
            handle: Rc::new(RefCell::new(None)),
            windows: try_use_windows(),
            clipboard: try_use_clipboard(),
        }
    }

    /// The editor's key filter.
    pub fn filter(&self) -> KeyFilter {
        let ctx = self.clone();
        Box::new(move |event, modifiers, handle| ctx.key(event, modifiers, handle))
    }

    /// The editor's `on_ready`: styles, places the cursor on `focus`, then hands the handle on.
    pub fn on_ready(&self, focus: Option<String>, then: impl Fn(EditorHandle) + 'static) -> Box<dyn Fn(EditorHandle)> {
        let ctx = self.clone();
        Box::new(move |handle: EditorHandle| {
            *ctx.handle.borrow_mut() = Some(handle.clone());
            ctx.init_styles(&handle);
            ctx.after_load(&handle, focus.as_deref());
            then(handle);
        })
    }

    pub fn panel(&self) -> Option<Panel> {
        self.panel.get_untracked()
    }

    pub fn echo(&self) -> String {
        self.echo.get_untracked()
    }

    pub fn preview_lines(&self) -> Vec<String> {
        self.preview_lines.get_untracked()
    }

    fn quit(&self) {
        if let Some(windows) = &self.windows {
            windows.quit();
        }
    }

    /// The cursor's line number and that line's text.
    fn cursor_line(&self, handle: &EditorHandle) -> (usize, String) {
        handle.query(|s| {
            let head = s.selections().primary().head;
            let line = s.line_col(head).line;
            let text = s.rope().line(line).to_string();
            (line, text.trim_end_matches(['\n', '\r']).to_owned())
        })
    }

    fn buffer_text(&self, handle: &EditorHandle) -> String {
        handle.query(|s| s.rope().to_string())
    }

    /// Hands the editor's text back to the session before anything reads it.
    fn stash(&self, handle: &EditorHandle) {
        let (line, _) = self.cursor_line(handle);
        let text = self.buffer_text(handle);
        self.session.borrow_mut().stash(text, line);
    }

    fn key(&self, event: &KeyEvent, modifiers: Modifiers, handle: &EditorHandle) -> bool {
        if self.panel.get_untracked().is_some() {
            self.panel_key(event, handle);
            return true;
        }
        let consumed = {
            let command = self.vim.borrow().command_input.clone();
            let search = self.vim.borrow().search_input.clone();
            if command.is_some() {
                self.line_key(event, handle, true);
                true
            } else if search.is_some() {
                self.line_key(event, handle, false);
                true
            } else {
                let step = {
                    let mut vim = self.vim.borrow_mut();
                    let mode = vim.mode;
                    keymap::translate(mode, &mut vim.pending, event, modifiers)
                };
                match step {
                    Step::Consume(list) => {
                        for action in list {
                            match action {
                                VimAction::App(app) => self.app(app, handle),
                                other => actions::perform(&mut self.vim.borrow_mut(), other, handle),
                            }
                        }
                        true
                    }
                    Step::Pending => true,
                    Step::PassThrough => {
                        // Insert-mode text goes to the editor; keep it out of the id prefix first.
                        self.clamp(handle);
                        false
                    }
                }
            }
        };
        self.clamp(handle);
        self.refresh(handle);
        consumed
    }

    /// Typing on the `:` or `/` line.
    fn line_key(&self, event: &KeyEvent, handle: &EditorHandle, command: bool) {
        let take = |vim: &mut VimState| if command { vim.command_input.take() } else { vim.search_input.take() };
        match &event.key {
            Key::Named(NamedKey::Enter) => {
                let input = take(&mut self.vim.borrow_mut()).unwrap_or_default();
                if command {
                    self.run_command(input.trim(), handle);
                } else if !input.is_empty() {
                    self.vim.borrow_mut().last_search = Some(input.clone());
                    actions::search_to(handle, &input, false);
                }
            }
            Key::Named(NamedKey::Escape) => {
                take(&mut self.vim.borrow_mut());
            }
            Key::Named(NamedKey::Backspace) => {
                let mut vim = self.vim.borrow_mut();
                let line = if command { vim.command_input.as_mut() } else { vim.search_input.as_mut() };
                if line.map(|l| l.pop().is_none()).unwrap_or(true) {
                    take(&mut vim);
                }
            }
            key => {
                if let Some(text) = key.inserted_text() {
                    let mut vim = self.vim.borrow_mut();
                    let line = if command { vim.command_input.as_mut() } else { vim.search_input.as_mut() };
                    if let Some(line) = line {
                        line.push_str(text);
                    }
                }
            }
        }
    }

    fn run_command(&self, command: &str, handle: &EditorHandle) {
        match command {
            "w" | "write" => self.app(AppAction::Save, handle),
            "wq" | "x" => {
                *self.quit_after_apply.borrow_mut() = true;
                self.app(AppAction::Save, handle);
            }
            "q" | "quit" => self.app(AppAction::Quit { force: false }, handle),
            "q!" | "qa!" => self.app(AppAction::Quit { force: true }, handle),
            "e!" | "e" => self.app(AppAction::Reload, handle),
            "" => {}
            other => {
                if let Some(path) = other.strip_prefix("cd ").or_else(|| other.strip_prefix("e ")) {
                    let path = expand_home(path.trim());
                    self.go(handle, &path, None);
                } else {
                    self.echo.set(format!("not a command: {other}"));
                }
            }
        }
    }

    fn panel_key(&self, event: &KeyEvent, handle: &EditorHandle) {
        let confirms = self.panel.get_untracked().map(|p| p.confirms).unwrap_or(false);
        let yes = matches!(&event.key, Key::Named(NamedKey::Enter))
            || matches!(&event.key, Key::Character(c) if c.as_str() == "y");
        let no = matches!(&event.key, Key::Named(NamedKey::Escape))
            || matches!(&event.key, Key::Character(c) if c.as_str() == "n" || c.as_str() == "q");
        if confirms && yes {
            self.panel.set(None);
            self.apply(handle);
        } else if !confirms || no {
            self.panel.set(None);
            *self.plan.borrow_mut() = None;
            *self.quit_after_apply.borrow_mut() = false;
            if confirms {
                self.echo.set("cancelled, nothing changed".into());
            }
        }
    }

    fn app(&self, action: AppAction, handle: &EditorHandle) {
        match action {
            AppAction::Open => {
                let (_, line) = self.cursor_line(handle);
                let Some(target) = self.session.borrow().target(&line) else { return };
                if !target.exists {
                    self.echo.set(format!("{} does not exist yet; save first", target.path.display()));
                } else if target.kind == Some(Kind::Dir) || target.path.is_dir() {
                    self.go(handle, &target.path, None);
                } else {
                    open_external(&target.path);
                    self.echo.set(format!("opened {}", target.path.display()));
                }
            }
            AppAction::OpenExternal => {
                let (_, line) = self.cursor_line(handle);
                let target = self.session.borrow().target(&line);
                match target {
                    Some(t) if t.exists => open_external(&t.path),
                    _ => open_external(&self.session.borrow().current),
                }
            }
            AppAction::Parent => {
                self.stash(handle);
                let left = self.session.borrow_mut().parent();
                match left {
                    Ok(child) => self.after_load(handle, child.as_deref()),
                    Err(e) => self.echo.set(e.to_string()),
                }
            }
            AppAction::StartDir => {
                let start = self.session.borrow().start.clone();
                self.go(handle, &start, None);
            }
            AppAction::Home => self.go(handle, &expand_home("~"), None),
            AppAction::ToggleHidden => {
                self.stash(handle);
                let show = !self.session.borrow().show_hidden;
                let result = self.session.borrow_mut().set_hidden(show);
                match result {
                    Ok(()) => {
                        self.after_load(handle, None);
                        self.echo.set(if show { "showing hidden files" } else { "hiding hidden files" }.into());
                    }
                    Err(e) => self.echo.set(e),
                }
            }
            AppAction::TogglePreview => {
                self.preview_on.update(|on| *on = !*on);
                *self.previewed.borrow_mut() = None;
            }
            AppAction::YankPath => {
                let (_, line) = self.cursor_line(handle);
                let path = self.session.borrow().target(&line).map(|t| t.path)
                    .unwrap_or_else(|| self.session.borrow().current.clone());
                let text = path.display().to_string();
                if let Some(clipboard) = &self.clipboard {
                    clipboard.set_text(ClipboardKind::Standard, text.clone());
                }
                self.echo.set(format!("copied {text}"));
            }
            AppAction::Help => self.panel.set(Some(help())),
            AppAction::Reload => {
                self.session.borrow_mut().discard();
                self.after_load(handle, None);
                self.echo.set("reloaded, edits dropped".into());
            }
            AppAction::Save => self.save(handle),
            AppAction::Quit { force } => {
                self.stash(handle);
                if !force && self.session.borrow().is_modified() {
                    self.echo.set("unsaved edits: :w to save, :q! to drop them".into());
                } else {
                    self.quit();
                }
            }
            AppAction::StartCommand => self.vim.borrow_mut().command_input = Some(String::new()),
        }
    }

    /// Goes to `dir`, keeping every buffer's edits.
    fn go(&self, handle: &EditorHandle, dir: &Path, focus: Option<&str>) {
        self.stash(handle);
        let result = self.session.borrow_mut().navigate(dir);
        match result {
            Ok(()) => self.after_load(handle, focus),
            Err(e) => self.echo.set(format!("{}: {e}", dir.display())),
        }
    }

    /// Files dropped from another application: a copy into the current directory, confirmed
    /// like any other save.
    pub fn drop_paths(&self, paths: &[PathBuf]) {
        let Some(handle) = self.handle.borrow().clone() else { return };
        self.stash(&handle);
        let planned = self.session.borrow().plan_drop(paths);
        match planned {
            Ok(plan) if plan.is_empty() => self.echo.set("already here".into()),
            Ok(plan) => self.confirm(plan),
            Err(problems) => self.panel.set(Some(Panel {
                title: "Cannot drop here".into(),
                lines: problems.into_iter().map(|p| (p, "error")).collect(),
                hint: "any key".into(),
                confirms: false,
            })),
        }
    }

    fn confirm(&self, plan: Plan) {
        let lines = plan
            .ops
            .iter()
            .map(|op| {
                let kind = if matches!(op, plan::Op::Delete { .. }) { "delete" } else { "op" };
                (op.to_string(), kind)
            })
            .collect();
        self.panel.set(Some(Panel {
            title: format!("Apply {}?", plan::summary(&plan)),
            lines,
            hint: "y / Enter to apply, n / Esc to cancel (deletes go to the trash)".into(),
            confirms: true,
        }));
        *self.plan.borrow_mut() = Some(plan);
    }

    fn save(&self, handle: &EditorHandle) {
        self.stash(handle);
        let planned = self.session.borrow().plan();
        match planned {
            Err(errors) => {
                *self.quit_after_apply.borrow_mut() = false;
                self.panel.set(Some(Panel {
                    title: format!("Cannot save: {} problem(s)", errors.len()),
                    lines: errors.iter().map(|e| (e.to_string(), "error")).collect(),
                    hint: "any key to go back and fix the buffer".into(),
                    confirms: false,
                }));
            }
            Ok(plan) if plan.is_empty() => {
                self.echo.set("nothing to save".into());
                if *self.quit_after_apply.borrow() {
                    self.quit();
                }
            }
            Ok(plan) => self.confirm(plan),
        }
    }

    fn apply(&self, handle: &EditorHandle) {
        let Some(plan) = self.plan.borrow_mut().take() else { return };
        let result = self.session.borrow_mut().apply(&plan, &mut *self.trash.borrow_mut());
        match result {
            Ok(n) => {
                self.echo.set(format!("applied {n} operation(s)"));
                if *self.quit_after_apply.borrow() {
                    self.quit();
                }
            }
            Err(e) => {
                self.panel.set(Some(Panel {
                    title: "Not fully applied".into(),
                    lines: vec![(e.to_string(), "error")],
                    hint: "any key; the buffer shows the disk as it is now".into(),
                    confirms: false,
                }));
            }
        }
        *self.quit_after_apply.borrow_mut() = false;
        self.after_load(handle, None);
    }

    /// Puts the session's current buffer into the editor, with the cursor on `focus` or where it was.
    fn after_load(&self, handle: &EditorHandle, focus: Option<&str>) {
        let (text, line) = {
            let session = self.session.borrow();
            let line = focus.and_then(|name| session.line_of(name)).unwrap_or_else(|| session.cursor());
            (session.text().to_owned(), line)
        };
        handle.set_text(&text);
        *self.last_styled.borrow_mut() = None;
        *self.previewed.borrow_mut() = None;
        actions::enter_mode(&mut self.vim.borrow_mut(), Mode::Normal, handle);
        handle.command(Command::Move { motion: Motion::GotoLine(line), count: 1, extend: false });
        handle.command(Command::Scroll(ScrollCmd::CursorCenter));
        self.clamp(handle);
        self.refresh(handle);
    }

    /// Keeps the caret out of the hidden id prefix, as oil.nvim does.
    fn clamp(&self, handle: &EditorHandle) {
        if matches!(self.vim.borrow().mode, Mode::Visual | Mode::VisualLine) {
            return;
        }
        let target = handle.query(|s| {
            let head = s.selections().primary().head;
            let line = s.line_col(head).line;
            let start = s.rope().line_to_byte(line);
            let text = s.rope().line(line).to_string();
            let min = start + prefix_len(&text);
            (head < min).then_some(min)
        });
        if let Some(at) = target {
            handle.command(Command::SetSelections { selections: vec![Selection::caret(at)], primary: 0 });
        }
    }

    /// Shows the entry under the caret in the preview pane, reading it only when it changed.
    fn update_preview(&self, handle: &EditorHandle) {
        let (_, line) = self.cursor_line(handle);
        let (target, show_hidden) = {
            let session = self.session.borrow();
            (session.target(&line), session.show_hidden)
        };
        let path = target.filter(|t| t.exists).map(|t| t.path);
        if *self.previewed.borrow() == path {
            return;
        }
        *self.previewed.borrow_mut() = path.clone();
        let Some(path) = path else {
            self.preview_title.set(String::new());
            self.preview_lines.set(Vec::new());
            self.preview_image.set(None);
            return;
        };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (title, lines, image) = match preview::preview(&path, 200, show_hidden) {
            Preview::Dir { names, total } => (format!("{name}/  {total} entries"), names, None),
            Preview::Text { lines, truncated } => {
                (format!("{name}{}", if truncated { "  (first lines)" } else { "" }), lines, None)
            }
            Preview::Image(p) => (name, Vec::new(), Some(p.display().to_string())),
            Preview::Info(info) => (name, vec![info], None),
        };
        self.preview_title.set(title);
        self.preview_lines.set(lines);
        self.preview_image.set(image);
    }

    fn init_styles(&self, handle: &EditorHandle) {
        let style = |color: &'static str, bold: bool| TextStyle { color: Some(color.into()), bold, ..TextStyle::default() };
        handle.set_text_styles(vec![style("oil-id", false), style("oil-dir", true), style("oil-link", false), style("oil-new", false)]);
    }

    /// Restyles the buffer when its text changed, and updates the header and status line.
    fn refresh(&self, handle: &EditorHandle) {
        let revision = handle.query(|s| s.revision());
        if *self.last_styled.borrow() != Some(revision) {
            *self.last_styled.borrow_mut() = Some(revision);
            let text = self.buffer_text(handle);
            let session = self.session.borrow();
            let spans: Vec<StyleSpans> = text
                .split('\n')
                .map(|line| {
                    let mut spans = StyleSpans::new();
                    let (id, rest) = split_id(line);
                    let plen = (line.len() - rest.len()) as u32;
                    let end = line.len() as u32;
                    if id.is_some() {
                        spans.push((0, plen, 0));
                    }
                    let kind = id.and_then(|id| session.snapshot.entry(id)).map(|e| e.kind);
                    let style = if rest.ends_with('/') {
                        Some(1)
                    } else if kind == Some(Kind::Link) {
                        Some(2)
                    } else if id.is_none() && !rest.trim().is_empty() {
                        Some(3)
                    } else {
                        None
                    };
                    if let Some(style) = style {
                        spans.push((plen, end, style));
                    }
                    spans
                })
                .collect();
            handle.put_text_styles(0, spans);
            drop(session);
            self.stash(handle);
            self.dirty.set(self.session.borrow().is_modified());
        }
        if self.preview_on.get_untracked() {
            self.update_preview(handle);
        }
        let session = self.session.borrow();
        let hidden = if session.show_hidden { "  (hidden shown)" } else { "" };
        self.path.set(format!("{}/{hidden}", tilde(&session.current)).replace("//", "/"));
        let vim = self.vim.borrow();
        self.mode.set(vim.mode.label());
        self.cmdline.set(
            vim.command_input.as_ref().map(|c| format!(":{c}"))
                .or_else(|| vim.search_input.as_ref().map(|s| format!("/{s}"))),
        );
        let pending = vim.pending.echo();
        if !pending.is_empty() {
            self.echo.set(pending);
        }
    }
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;

/// A path with the home directory written as `~`.
fn tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn expand_home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
    match path.strip_prefix('~') {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(path),
    }
}

/// Opens a path in its default application, without waiting for it.
fn open_external(path: &Path) {
    match std::process::Command::new("xdg-open").arg(path).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("oilfm: xdg-open: {e}"),
    }
}

fn help() -> Panel {
    let keys = [
        ("Enter", "open: a directory here, a file in its application"),
        ("-  /  _  /  ~", "parent, start directory, home"),
        ("edit lines", "rename by editing a name; dd deletes; o adds (end with / for a directory)"),
        ("dd … p", "move, across directories too; yy … p copies"),
        (":w  Ctrl-s", "save: shows the planned operations, y applies them"),
        ("gR  :e!", "drop all edits and read again"),
        ("g.", "show or hide dot files"),
        ("gx  gy", "open externally, copy the path"),
        (":q  :q!  :wq", "quit, quit dropping edits, save and quit"),
        (":cd PATH", "go to a directory"),
    ];
    Panel {
        title: "oilfm keys".into(),
        lines: keys.iter().map(|(k, v)| (format!("{k:<16} {v}"), "op")).collect(),
        hint: "any key to close".into(),
        confirms: false,
    }
}
