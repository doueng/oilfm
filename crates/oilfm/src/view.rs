//! The window: the buffer drawn from an [`Editor`], a preview, a status line and the
//! confirmation panel, glued to a [`Session`].

use std::path::{Path, PathBuf};

use gpui::{
    ClipboardItem, Context, ExternalPaths, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    ObjectFit, ParentElement, Render, ScrollStrategy, SharedString, Styled, UniformListScrollHandle,
    Window, div, img, prelude::*, px, rgb, uniform_list,
};
use oilfm_core::buffer::split_id;
use oilfm_core::editor::{AppAction, Editor, Key, Mode, Outcome};
use oilfm_core::exec::Trash;
use oilfm_core::listing::Kind;
use oilfm_core::plan::{self, Plan};
use oilfm_core::preview::{self, Preview};
use oilfm_core::session::Session;

const BG: u32 = 0x1e1e2e;
const BAR: u32 = 0x181825;
const TEXT: u32 = 0xcdd6f4;
const DIM: u32 = 0x585b70;
const BLUE: u32 = 0x89b4fa;
const GREEN: u32 = 0xa6e3a1;
const TEAL: u32 = 0x94e2d5;
const RED: u32 = 0xf38ba8;
const YELLOW: u32 = 0xf9e2af;
const MAUVE: u32 = 0xcba6f7;
const CURSOR: u32 = 0xf5e0dc;
const SELECT: u32 = 0x45475a;

/// The length in chars of a line's hidden id prefix (`/012 `), or 0 for a new line.
pub fn protect(line: &str) -> usize {
    match split_id(line) {
        (Some(_), rest) => line[..line.len() - rest.len()].chars().count(),
        (None, _) => 0,
    }
}

/// What the panel over the buffer shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub title: String,
    pub lines: Vec<(String, u32)>,
    pub hint: String,
    /// Whether y/Enter applies the pending plan.
    pub confirms: bool,
}

#[derive(Default)]
struct PreviewPane {
    path: Option<PathBuf>,
    title: String,
    lines: Vec<String>,
    image: Option<PathBuf>,
}

pub struct FileManager {
    pub session: Session,
    pub editor: Editor,
    trash: Box<dyn Trash>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    mono: SharedString,
    plan: Option<Plan>,
    pub panel: Option<Panel>,
    pub echo: String,
    quit_after_apply: bool,
    pub preview_on: bool,
    preview: PreviewPane,
    last_revision: Option<u64>,
    dirty: bool,
    /// The row and position of a left press that may become a drag out of the window.
    press: Option<(usize, Point<Pixels>)>,
}

impl FileManager {
    pub fn new(
        session: Session,
        trash: Box<dyn Trash>,
        mono: SharedString,
        focus_name: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let editor = Editor::new(session.text(), protect);
        let mut this = FileManager {
            session,
            editor,
            trash,
            focus,
            scroll: UniformListScrollHandle::new(),
            mono,
            plan: None,
            panel: None,
            echo: "g? for keys".into(),
            quit_after_apply: false,
            preview_on: true,
            preview: PreviewPane::default(),
            last_revision: None,
            dirty: false,
            press: None,
        };
        this.after_load(focus_name.as_deref());
        this
    }

    /// The editor's current line.
    fn current_line(&self) -> String {
        self.editor.lines()[self.editor.cursor().0].clone()
    }

    /// Hands the editor's text back to the session before anything reads it.
    fn stash(&mut self) {
        self.session.stash(self.editor.text(), self.editor.cursor().0);
    }

    /// Puts the session's current buffer into the editor, the cursor on `focus` or where it was.
    fn after_load(&mut self, focus: Option<&str>) {
        let line = focus.and_then(|name| self.session.line_of(name)).unwrap_or_else(|| self.session.cursor());
        self.editor.set_text(self.session.text());
        self.editor.goto_row(line);
        self.preview.path = None;
        self.last_revision = None;
        self.scroll.scroll_to_item(line, ScrollStrategy::Center);
        self.refresh();
    }

    /// Recomputes what depends on the text and the cursor.
    fn refresh(&mut self) {
        if self.last_revision != Some(self.editor.revision()) {
            self.last_revision = Some(self.editor.revision());
            self.stash();
            self.dirty = self.session.is_modified();
        }
        if self.preview_on {
            self.update_preview();
        }
    }

    /// Translates a GPUI key press into the editor's vocabulary.
    fn translate(event: &KeyDownEvent) -> Option<(Key, bool)> {
        let ks = &event.keystroke;
        let ctrl = ks.modifiers.control;
        let key = match ks.key.as_str() {
            "escape" => Key::Esc,
            "enter" => Key::Enter,
            "backspace" => Key::Backspace,
            "delete" => Key::Delete,
            "tab" => Key::Tab,
            "left" => Key::Left,
            "right" => Key::Right,
            "up" => Key::Up,
            "down" => Key::Down,
            "home" => Key::Home,
            "end" => Key::End,
            "pageup" => Key::PageUp,
            "pagedown" => Key::PageDown,
            "space" => Key::Char(' '),
            key => {
                let typed = ks.key_char.as_deref().filter(|c| !ctrl && c.chars().count() == 1).unwrap_or(key);
                let mut chars = typed.chars();
                let c = chars.next()?;
                if chars.next().is_some() {
                    return None;
                }
                Key::Char(if ks.modifiers.shift && ks.key_char.is_none() { c.to_ascii_uppercase() } else { c })
            }
        };
        if ks.modifiers.alt || ks.modifiers.platform {
            return None;
        }
        Some((key, ctrl))
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, ctrl)) = Self::translate(event) else {
            cx.propagate();
            return;
        };
        if self.panel.is_some() {
            self.panel_key(key, cx);
            cx.notify();
            return;
        }
        match self.editor.key(key, ctrl) {
            Outcome::Handled => {}
            Outcome::App(action) => self.app(action, window, cx),
            Outcome::Ignored => cx.propagate(),
        }
        self.scroll.scroll_to_item(self.editor.cursor().0, ScrollStrategy::Top);
        self.refresh();
        cx.notify();
    }

    fn panel_key(&mut self, key: Key, cx: &mut Context<Self>) {
        let confirms = self.panel.as_ref().is_some_and(|p| p.confirms);
        let yes = matches!(key, Key::Enter | Key::Char('y'));
        let no = matches!(key, Key::Esc | Key::Char('n') | Key::Char('q'));
        if confirms && yes {
            self.panel = None;
            self.apply(cx);
        } else if !confirms || no {
            self.panel = None;
            self.plan = None;
            self.quit_after_apply = false;
            if confirms {
                self.echo = "cancelled, nothing changed".into();
            }
        }
    }

    pub fn app(&mut self, action: AppAction, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            AppAction::Open => {
                let Some(target) = self.session.target(&self.current_line()) else { return };
                if !target.exists {
                    self.echo = format!("{} does not exist yet; save first", target.path.display());
                } else if target.kind == Some(Kind::Dir) || target.path.is_dir() {
                    self.go(&target.path, None);
                } else {
                    open_external(&target.path);
                    self.echo = format!("opened {}", target.path.display());
                }
            }
            AppAction::OpenExternal => match self.session.target(&self.current_line()) {
                Some(t) if t.exists => open_external(&t.path),
                _ => open_external(&self.session.current.clone()),
            },
            AppAction::Parent => {
                self.stash();
                match self.session.parent() {
                    Ok(child) => self.after_load(child.as_deref()),
                    Err(e) => self.echo = e.to_string(),
                }
            }
            AppAction::StartDir => {
                let start = self.session.start.clone();
                self.go(&start, None);
            }
            AppAction::Home => self.go(&expand_home("~"), None),
            AppAction::ToggleHidden => {
                self.stash();
                let show = !self.session.show_hidden;
                match self.session.set_hidden(show) {
                    Ok(()) => {
                        self.after_load(None);
                        self.echo = if show { "showing hidden files" } else { "hiding hidden files" }.into();
                    }
                    Err(e) => self.echo = e,
                }
            }
            AppAction::TogglePreview => {
                self.preview_on = !self.preview_on;
                self.preview.path = None;
            }
            AppAction::YankPath => {
                let path = self
                    .session
                    .target(&self.current_line())
                    .map(|t| t.path)
                    .unwrap_or_else(|| self.session.current.clone());
                let text = path.display().to_string();
                self.echo = match crate::clip::copy(&text) {
                    crate::clip::Copied::Kept => format!("copied {text}"),
                    crate::clip::Copied::WhileOpen(why) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        format!("copied {text} (until oilfm closes: {why})")
                    }
                };
            }
            AppAction::Help => self.panel = Some(help()),
            AppAction::Reload => {
                self.session.discard();
                self.after_load(None);
                self.echo = "reloaded, edits dropped".into();
            }
            AppAction::Save => self.save(),
            AppAction::Drag => {
                self.echo = "dragging out to other applications is not built yet".into();
            }
            AppAction::Command(command) => self.run_command(&command, window, cx),
        }
    }

    fn run_command(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            "w" | "write" => self.save(),
            "wq" | "x" => {
                self.quit_after_apply = true;
                self.save();
                if self.panel.is_none() && self.plan.is_none() && self.quit_after_apply {
                    cx.quit();
                }
            }
            "q" | "quit" => {
                self.stash();
                if self.session.is_modified() {
                    self.echo = "unsaved edits: :w to save, :q! to drop them".into();
                } else {
                    cx.quit();
                }
            }
            "q!" | "qa!" => cx.quit(),
            "e!" | "e" => self.app(AppAction::Reload, window, cx),
            "" => {}
            other => {
                if let Some(path) = other.strip_prefix("cd ").or_else(|| other.strip_prefix("e ")) {
                    let path = expand_home(path.trim());
                    self.go(&path, None);
                } else {
                    self.echo = format!("not a command: {other}");
                }
            }
        }
    }

    /// Goes to `dir`, keeping every buffer's edits.
    fn go(&mut self, dir: &Path, focus: Option<&str>) {
        self.stash();
        match self.session.navigate(dir) {
            Ok(()) => self.after_load(focus),
            Err(e) => self.echo = format!("{}: {e}", dir.display()),
        }
    }

    pub fn save(&mut self) {
        self.stash();
        match self.session.plan() {
            Err(errors) => {
                self.quit_after_apply = false;
                self.panel = Some(Panel {
                    title: format!("Cannot save: {} problem(s)", errors.len()),
                    lines: errors.iter().map(|e| (e.to_string(), RED)).collect(),
                    hint: "any key to go back and fix the buffer".into(),
                    confirms: false,
                });
            }
            Ok(plan) if plan.is_empty() => self.echo = "nothing to save".into(),
            Ok(plan) => self.confirm(plan),
        }
    }

    fn confirm(&mut self, plan: Plan) {
        let lines = plan
            .ops
            .iter()
            .map(|op| (op.to_string(), if matches!(op, plan::Op::Delete { .. }) { RED } else { TEXT }))
            .collect();
        self.panel = Some(Panel {
            title: format!("Apply {}?", plan::summary(&plan)),
            lines,
            hint: if plan.ops.iter().any(|op| matches!(op, plan::Op::Delete { .. })) {
                "y/Enter apply · n/Esc cancel · deletes go to the trash".into()
            } else {
                "y/Enter apply · n/Esc cancel".into()
            },
            confirms: true,
        });
        self.plan = Some(plan);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.take() else { return };
        match self.session.apply(&plan, self.trash.as_mut()) {
            Ok(n) => {
                self.echo = format!("applied {n} operation(s)");
                if self.quit_after_apply {
                    cx.quit();
                }
            }
            Err(e) => {
                self.panel = Some(Panel {
                    title: "Not fully applied".into(),
                    lines: vec![(e.to_string(), RED)],
                    hint: "any key; the buffer shows the disk as it is now".into(),
                    confirms: false,
                });
            }
        }
        self.quit_after_apply = false;
        self.after_load(None);
    }

    /// A left press on a row: moves the cursor there (a double click opens it), and may start a
    /// drag. A press inside a visual selection keeps it, so the whole selection can be dragged.
    fn mouse_down(&mut self, row: usize, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
        let in_selection = self.editor.selected_rows().is_some_and(|(a, b)| row >= a && row <= b);
        if !in_selection {
            self.editor.key(Key::Esc, false);
            self.editor.goto_row(row);
        }
        self.press = Some((row, e.position));
        if e.click_count == 2 {
            self.press = None;
            self.app(AppAction::Open, window, cx);
        }
        self.refresh();
        cx.notify();
    }

    fn mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((row, at)) = self.press else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let d = e.position - at;
        if f32::from(d.x).abs() + f32::from(d.y).abs() < 8. {
            return;
        }
        self.press = None;
        let paths = self.drag_paths(row);
        if paths.is_empty() {
            self.echo = "nothing to drag: save new entries first".into();
        } else {
            let uris: Vec<String> = paths.iter().map(|p| oilfm_core::uri::file_uri(p)).collect();
            self.echo = if gpui_linux::start_file_drag(&uris) {
                format!("dragging {} item(s)", uris.len())
            } else {
                "dragging out needs Wayland".into()
            };
        }
        cx.notify();
    }

    /// The existing entries a drag from `row` carries: the visual selection holding it, or the row.
    pub fn drag_paths(&self, row: usize) -> Vec<PathBuf> {
        let (top, bottom) = self.editor.selected_rows().filter(|(a, b)| row >= *a && row <= *b).unwrap_or((row, row));
        (top..=bottom)
            .filter_map(|r| self.session.target(&self.editor.lines()[r]))
            .filter(|t| t.exists)
            .map(|t| t.path)
            .collect()
    }

    /// Files dropped from another application: a copy into the current directory, confirmed
    /// like any other save.
    pub fn drop_paths(&mut self, paths: &[PathBuf]) {
        self.stash();
        match self.session.plan_drop(paths) {
            Ok(plan) if plan.is_empty() => self.echo = "already here".into(),
            Ok(plan) => self.confirm(plan),
            Err(problems) => {
                self.panel = Some(Panel {
                    title: "Cannot drop here".into(),
                    lines: problems.into_iter().map(|p| (p, RED)).collect(),
                    hint: "any key".into(),
                    confirms: false,
                })
            }
        }
    }

    /// Reads the entry under the cursor into the preview pane, when it changed.
    fn update_preview(&mut self) {
        let target = self.session.target(&self.current_line());
        let path = target.filter(|t| t.exists).map(|t| t.path);
        if self.preview.path == path && path.is_some() {
            return;
        }
        self.preview = PreviewPane { path: path.clone(), ..PreviewPane::default() };
        let Some(path) = path else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match preview::preview(&path, 200, self.session.show_hidden) {
            Preview::Dir { names, total } => {
                self.preview.title = format!("{name}/  {total} entries");
                self.preview.lines = names;
            }
            Preview::Text { lines, truncated } => {
                self.preview.title = format!("{name}{}", if truncated { "  (first lines)" } else { "" });
                self.preview.lines = lines;
            }
            Preview::Image(p) => {
                self.preview.title = name;
                self.preview.image = Some(p);
            }
            Preview::Info(info) => {
                self.preview.title = name;
                self.preview.lines = vec![info];
            }
        }
    }

    #[cfg(test)]
    pub fn preview_lines(&self) -> &[String] {
        &self.preview.lines
    }

    /// One buffer line: dim id, coloured name, the cursor and the selection.
    fn render_line(&self, row: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let line = &self.editor.lines()[row];
        let (id, rest) = split_id(line);
        let plen = protect(line);
        let kind = id.and_then(|id| self.session.snapshot.entry(id)).map(|e| e.kind);
        let name_color = if rest.ends_with('/') {
            BLUE
        } else if kind == Some(Kind::Link) {
            TEAL
        } else if id.is_none() && !rest.trim().is_empty() {
            GREEN
        } else {
            TEXT
        };
        let (crow, ccol) = self.editor.cursor();
        let mode = self.editor.mode();
        let on_cursor_row = crow == row && self.panel.is_none();
        let selection = self.editor.selection_in(row);
        let mut chars: Vec<char> = line.chars().collect();
        if on_cursor_row && ccol >= chars.len() {
            chars.push(' ');
        }
        if chars.is_empty() {
            chars.push(' ');
        }
        // Runs of chars with one look: (text, colour, background, bold, cursor bar).
        let mut runs: Vec<(String, u32, Option<u32>, bool, bool)> = Vec::new();
        for (i, c) in chars.iter().enumerate() {
            let selected = selection.is_some_and(|(a, b)| i >= a && i < b);
            let block = on_cursor_row && i == ccol && mode != Mode::Insert;
            let bar = on_cursor_row && i == ccol && mode == Mode::Insert;
            let color = if block { BG } else if i < plen { DIM } else { name_color };
            let bg = if block { Some(CURSOR) } else if selected { Some(SELECT) } else { None };
            let bold = i >= plen && name_color == BLUE;
            match runs.last_mut() {
                Some(run) if run.1 == color && run.2 == bg && run.3 == bold && !block && !bar && !run.4 => run.0.push(*c),
                _ => runs.push((c.to_string(), color, bg, bold, bar)),
            }
            if block {
                runs.push((String::new(), color, None, bold, false));
            }
        }
        let mut el = div()
            .flex()
            .flex_row()
            .w_full()
            .h(px(22.))
            .pl_2()
            .whitespace_nowrap()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| this.mouse_down(row, e, window, cx)),
            );
        if on_cursor_row {
            el = el.bg(rgb(0x262637));
        }
        for (text, color, bg, bold, bar) in runs.into_iter().filter(|r| !r.0.is_empty()) {
            if bar {
                el = el.child(div().w(px(2.)).h(px(18.)).bg(rgb(CURSOR)));
            }
            let mut span = div().text_color(rgb(color)).child(text);
            if let Some(bg) = bg {
                span = span.bg(rgb(bg));
            }
            if bold {
                span = span.font_weight(FontWeight::BOLD);
            }
            el = el.child(span);
        }
        el
    }
}

impl Render for FileManager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Half a page of rows for Ctrl-d and Ctrl-u.
        self.editor.half_page = ((f32::from(window.viewport_size().height) / 22.) as usize / 2).max(1);
        let header = format!(
            "{}/{}{}",
            tilde(&self.session.current),
            if self.session.show_hidden { "  (hidden shown)" } else { "" },
            if self.dirty { "  [+]" } else { "" }
        )
        .replace("//", "/");
        let count = self.editor.lines().len();
        let list = uniform_list(
            "buffer",
            count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                range.map(|row| this.render_line(row, cx).into_any_element()).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .h_full();

        let mode = self.editor.mode();
        let mode_bg = match mode {
            Mode::Insert => GREEN,
            Mode::Visual | Mode::VisualLine => MAUVE,
            Mode::Normal => BLUE,
        };
        let status_right = if self.editor.pending().is_empty() { self.echo.clone() } else { self.editor.pending() };

        let mut body = div().flex().flex_row().flex_1().min_h_0().child(list);
        if self.preview_on {
            let mut pane = div()
                .w(gpui::relative(0.42))
                .h_full()
                .flex()
                .flex_col()
                .px_3()
                .py_1()
                .gap_0p5()
                .bg(rgb(BAR))
                .border_l_1()
                .border_color(rgb(0x313244))
                .overflow_hidden()
                .child(div().text_color(rgb(0x9399b2)).text_size(px(13.)).pb_1().child(self.preview.title.clone()));
            if let Some(image) = &self.preview.image {
                pane = pane.child(img(image.clone()).w_full().h(gpui::relative(0.7)).object_fit(ObjectFit::Contain));
            } else {
                for line in &self.preview.lines {
                    pane = pane.child(
                        div().text_size(px(13.)).text_color(rgb(0xa6adc8)).whitespace_nowrap().child(line.clone()),
                    );
                }
            }
            body = body.child(pane);
        }

        let mut root = div()
            .id("oilfm")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| this.on_key(event, window, cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _window, cx| this.mouse_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _window, _cx| this.press = None))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
                this.drop_paths(paths.paths());
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .relative()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(self.mono.clone())
            .text_size(px(15.))
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .bg(rgb(BAR))
                    .text_color(rgb(BLUE))
                    .font_weight(FontWeight::BOLD)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(header),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .bg(rgb(BAR))
                    .text_size(px(13.))
                    .child(
                        div().px_2().rounded_sm().bg(rgb(mode_bg)).text_color(rgb(0x11111b)).font_weight(FontWeight::BOLD).child(mode.label()),
                    )
                    .child(div().text_color(rgb(YELLOW)).child(self.editor.cmdline().unwrap_or_default()))
                    .child(div().flex_1())
                    .child(div().text_color(rgb(0xbac2de)).child(status_right)),
            );
        if let Some(panel) = &self.panel {
            let mut card = div()
                .absolute()
                .top(gpui::relative(0.12))
                .left(gpui::relative(0.1))
                .w(gpui::relative(0.8))
                .max_h(gpui::relative(0.76))
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap_1()
                .p_4()
                .bg(rgb(0x11111b))
                .border_1()
                .border_color(rgb(0x585b70))
                .rounded_md()
                .child(div().text_color(rgb(YELLOW)).font_weight(FontWeight::BOLD).pb_2().child(panel.title.clone()));
            for (line, color) in &panel.lines {
                let mut l = div().text_color(rgb(*color)).child(line.clone());
                if *color == RED {
                    l = l.font_weight(FontWeight::BOLD);
                }
                card = card.child(l);
            }
            card = card.child(div().text_color(rgb(0x6c7086)).pt_2().child(panel.hint.clone()));
            root = root.child(card);
        }
        window.set_window_title(&format!("oilfm {}", tilde(&self.session.current)));
        root
    }
}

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
    match crate::env::child_command("xdg-open").arg(path).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => eprintln!("oilfm: xdg-open: {e}"),
    }
}

fn help() -> Panel {
    let keys = [
        ("l  Enter", "open: a directory here, a file in its application"),
        ("h  -", "parent directory, with the cursor on the one you left"),
        ("_  ~", "start directory, home"),
        ("edit a name", "rename (cw, ciw, A, r…); o / O adds a line, end it with / for a directory"),
        ("dd … p", "move, across directories too; yy … p copies; V selects lines"),
        (":w  Ctrl-s", "save: shows the planned operations, y applies them"),
        ("gR  :e!", "drop all edits and read again"),
        ("g.  gp", "show hidden files, toggle the preview"),
        ("gx  gy", "open externally, copy the path"),
        ("/  n  N", "search names"),
        (":q  :q!  :wq", "quit, quit dropping edits, save and quit"),
        (":cd PATH", "go to a directory"),
        ("drop files", "from another application: copied here after you confirm"),
    ];
    Panel {
        title: "oilfm keys".into(),
        lines: keys.iter().map(|(k, v)| (format!("{k:<14} {v}"), TEXT)).collect(),
        hint: "any key to close".into(),
        confirms: false,
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "view_tests.rs"]
mod tests;
