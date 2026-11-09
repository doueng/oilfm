//! A small vim-style line editor: the directory buffer's text, cursor, modes and registers.
//!
//! Pure data and no GUI, so every key is testable. The GUI turns key presses into [`Key`]s,
//! draws [`Editor::lines`], the cursor and the selection, and performs the [`AppAction`]s this
//! returns. `protect` gives the length (in chars) of a line's hidden id prefix; the cursor never
//! enters it, as in oil.nvim.

/// A key, with the text it types already resolved by the GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Esc,
    Enter,
    Backspace,
    Delete,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    /// `v`: characters on one line.
    Visual,
    /// `V`: whole lines.
    VisualLine,
}

impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
        }
    }
}

/// A file-manager command the editor's grammar produced, for the application to perform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppAction {
    /// `Enter`: open the entry under the cursor.
    Open,
    /// `-`
    Parent,
    /// `_`
    StartDir,
    /// `~`
    Home,
    /// `g.`
    ToggleHidden,
    /// `gp`, `Ctrl-p`
    TogglePreview,
    /// `gx`
    OpenExternal,
    /// `gy`
    YankPath,
    /// `g?`
    Help,
    /// `gR`
    Reload,
    /// `Ctrl-s`
    Save,
    /// `gd`: drag the entry under the cursor (or the selected lines) out of the window.
    Drag,
    /// A `:` command line, without the colon.
    Command(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The key did something (or was part of a longer command).
    Handled,
    /// The key asked for a file-manager command.
    App(AppAction),
    /// Not a key this editor uses.
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Delete,
    Change,
    Yank,
}

#[derive(Clone, Copy, Debug, Default)]
struct Pending {
    count: Option<usize>,
    op: Option<Op>,
    g: bool,
    replace: bool,
    /// `i` or `a` after an operator: a text object follows.
    object: Option<char>,
}

impl Pending {
    fn count(&self) -> usize {
        self.count.unwrap_or(1).max(1)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Register {
    text: String,
    linewise: bool,
}

#[derive(Clone, Debug)]
struct Snap {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

pub struct Editor {
    lines: Vec<String>,
    row: usize,
    col: usize,
    mode: Mode,
    pending: Pending,
    register: Option<Register>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    anchor: (usize, usize),
    cmdline: Option<(char, String)>,
    last_search: Option<String>,
    protect: fn(&str) -> usize,
    /// Lines a half page moves.
    pub half_page: usize,
    revision: u64,
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn byte_at(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Space,
    Word,
    Punct,
}

fn class(c: char, big: bool) -> Class {
    if c.is_whitespace() {
        Class::Space
    } else if big || c.is_alphanumeric() || c == '_' {
        Class::Word
    } else {
        Class::Punct
    }
}

impl Editor {
    pub fn new(text: &str, protect: fn(&str) -> usize) -> Editor {
        let mut editor = Editor {
            lines: Vec::new(),
            row: 0,
            col: 0,
            mode: Mode::Normal,
            pending: Pending::default(),
            register: None,
            undo: Vec::new(),
            redo: Vec::new(),
            anchor: (0, 0),
            cmdline: None,
            last_search: None,
            protect,
            half_page: 10,
            revision: 0,
        };
        editor.set_text(text);
        editor
    }

    /// Replaces the text (another directory), keeping registers so a cut can be pasted there.
    pub fn set_text(&mut self, text: &str) {
        self.lines = text.lines().map(str::to_owned).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.undo.clear();
        self.redo.clear();
        self.mode = Mode::Normal;
        self.pending = Pending::default();
        self.cmdline = None;
        self.row = 0;
        self.col = 0;
        self.clamp();
        self.revision += 1;
    }

    /// The text, one line per entry, ending in a newline.
    pub fn text(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Changes with every edit, so a view can tell whether to re-read the text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The `:` or `/` line being typed, with its prefix character.
    pub fn cmdline(&self) -> Option<String> {
        self.cmdline.as_ref().map(|(c, s)| format!("{c}{s}"))
    }

    /// What is typed of a command so far, for the status line.
    pub fn pending(&self) -> String {
        let p = &self.pending;
        let mut s = p.count.map(|c| c.to_string()).unwrap_or_default();
        s.push_str(match p.op {
            Some(Op::Delete) => "d",
            Some(Op::Change) => "c",
            Some(Op::Yank) => "y",
            None => "",
        });
        if let Some(o) = p.object {
            s.push(o);
        }
        if p.g {
            s.push('g');
        }
        if p.replace {
            s.push('r');
        }
        s
    }

    /// The selected rows (inclusive) in visual modes.
    pub fn selected_rows(&self) -> Option<(usize, usize)> {
        matches!(self.mode, Mode::Visual | Mode::VisualLine)
            .then(|| (self.anchor.0.min(self.row), self.anchor.0.max(self.row)))
    }

    /// The selected columns of `row` (char range), in visual modes.
    pub fn selection_in(&self, row: usize) -> Option<(usize, usize)> {
        let (top, bottom) = self.selected_rows()?;
        if row < top || row > bottom {
            return None;
        }
        let len = char_len(&self.lines[row]);
        if self.mode == Mode::VisualLine {
            return Some((0, len.max(1)));
        }
        let (start, end) = self.ordered();
        let from = if row == start.0 { start.1 } else { 0 };
        let to = if row == end.0 { (end.1 + 1).min(len.max(1)) } else { len };
        Some((from, to))
    }

    pub fn goto_row(&mut self, row: usize) {
        self.row = row.min(self.lines.len() - 1);
        self.col = 0;
        self.clamp();
    }

    fn line(&self) -> &str {
        &self.lines[self.row]
    }

    fn min_col(&self, row: usize) -> usize {
        (self.protect)(&self.lines[row])
    }

    /// The largest column the cursor may take on `row`: past the end in insert mode.
    fn max_col(&self, row: usize) -> usize {
        let len = char_len(&self.lines[row]);
        if self.mode == Mode::Insert { len } else { len.saturating_sub(1) }
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len() - 1);
        let min = self.min_col(self.row);
        let max = self.max_col(self.row).max(min);
        self.col = self.col.clamp(min, max);
    }

    fn snapshot(&mut self) {
        self.undo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
        self.redo.clear();
        if self.undo.len() > 500 {
            self.undo.remove(0);
        }
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        let a = self.anchor;
        let b = (self.row, self.col);
        if a <= b { (a, b) } else { (b, a) }
    }

    /// Handles one key. `ctrl` is whether Control was held.
    pub fn key(&mut self, key: Key, ctrl: bool) -> Outcome {
        if self.cmdline.is_some() {
            return self.cmdline_key(key);
        }
        if ctrl {
            return self.ctrl_key(key);
        }
        let outcome = match self.mode {
            Mode::Insert => self.insert_key(key),
            _ => self.modal_key(key),
        };
        self.clamp();
        outcome
    }

    fn ctrl_key(&mut self, key: Key) -> Outcome {
        let Key::Char(c) = key else { return Outcome::Ignored };
        let outcome = match c.to_ascii_lowercase() {
            's' => {
                if self.mode == Mode::Insert {
                    self.leave_insert();
                }
                Outcome::App(AppAction::Save)
            }
            'p' => Outcome::App(AppAction::TogglePreview),
            'r' if self.mode == Mode::Normal => {
                self.redo_();
                Outcome::Handled
            }
            'd' | 'u' if self.mode != Mode::Insert => {
                let n = self.half_page.max(1);
                self.row = if c == 'd' { self.row + n } else { self.row.saturating_sub(n) };
                Outcome::Handled
            }
            'w' if self.mode == Mode::Insert => {
                let end = self.col;
                let start = self.word_back(self.row, self.col, false).1.max(self.min_col(self.row));
                if start < end && self.row == self.word_back(self.row, self.col, false).0 {
                    self.delete_chars(self.row, start, end);
                    self.col = start;
                }
                Outcome::Handled
            }
            '[' => self.key(Key::Esc, false),
            _ => Outcome::Ignored,
        };
        self.clamp();
        outcome
    }

    fn cmdline_key(&mut self, key: Key) -> Outcome {
        let Some((kind, mut text)) = self.cmdline.take() else { return Outcome::Ignored };
        match key {
            Key::Enter => {
                if kind == ':' {
                    return Outcome::App(AppAction::Command(text.trim().to_owned()));
                }
                if !text.is_empty() {
                    self.last_search = Some(text.clone());
                    self.search(&text, false);
                }
            }
            Key::Esc => {}
            Key::Backspace => {
                if text.pop().is_some() {
                    self.cmdline = Some((kind, text));
                }
            }
            Key::Char(c) => {
                text.push(c);
                self.cmdline = Some((kind, text));
            }
            _ => self.cmdline = Some((kind, text)),
        }
        Outcome::Handled
    }

    fn leave_insert(&mut self) {
        self.mode = Mode::Normal;
        self.col = self.col.saturating_sub(1);
        self.clamp();
    }

    fn insert_key(&mut self, key: Key) -> Outcome {
        match key {
            Key::Esc => self.leave_insert(),
            Key::Char(c) => {
                let row = self.row;
                let at = byte_at(&self.lines[row], self.col);
                self.lines[row].insert(at, c);
                self.col += 1;
                self.changed();
            }
            Key::Tab => return Outcome::Handled,
            Key::Enter => {
                let row = self.row;
                let at = byte_at(&self.lines[row], self.col);
                let rest = self.lines[row].split_off(at);
                self.lines.insert(row + 1, rest);
                self.row += 1;
                self.col = 0;
                self.changed();
            }
            Key::Backspace => {
                let min = self.min_col(self.row);
                if self.col > min {
                    self.delete_chars(self.row, self.col - 1, self.col);
                    self.col -= 1;
                } else if self.col == 0 && self.row > 0 && min == 0 && self.min_col(self.row - 1) <= char_len(&self.lines[self.row - 1]) {
                    // Join with the line above, unless that would bury an id mid-line.
                    let line = self.lines.remove(self.row);
                    self.row -= 1;
                    self.col = char_len(&self.lines[self.row]);
                    self.lines[self.row].push_str(&line);
                    self.changed();
                }
            }
            Key::Delete => {
                let len = char_len(self.line());
                if self.col < len {
                    self.delete_chars(self.row, self.col, self.col + 1);
                }
            }
            Key::Left => self.col = self.col.saturating_sub(1),
            Key::Right => self.col += 1,
            Key::Up => self.row = self.row.saturating_sub(1),
            Key::Down => self.row += 1,
            Key::Home => self.col = 0,
            Key::End => self.col = usize::MAX,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn delete_chars(&mut self, row: usize, from: usize, to: usize) -> String {
        let line = &mut self.lines[row];
        let (a, b) = (byte_at(line, from), byte_at(line, to));
        let removed = line[a..b].to_owned();
        line.replace_range(a..b, "");
        self.changed();
        removed
    }

    fn enter_insert(&mut self) {
        self.snapshot();
        self.mode = Mode::Insert;
    }

    fn modal_key(&mut self, key: Key) -> Outcome {
        let visual = matches!(self.mode, Mode::Visual | Mode::VisualLine);
        let c = match key {
            Key::Char(c) => c,
            Key::Esc => {
                self.pending = Pending::default();
                if visual {
                    self.mode = Mode::Normal;
                }
                return Outcome::Handled;
            }
            Key::Enter => {
                let idle = self.pending.op.is_none() && !visual;
                self.pending = Pending::default();
                return if idle { Outcome::App(AppAction::Open) } else { Outcome::Handled };
            }
            Key::Left => 'h',
            Key::Right => 'l',
            Key::Up => 'k',
            Key::Down => 'j',
            Key::Home => '0',
            Key::End => '$',
            Key::Backspace => 'h',
            Key::PageDown | Key::PageUp => {
                let n = self.half_page.max(1) * 2;
                self.row = if key == Key::PageDown { self.row + n } else { self.row.saturating_sub(n) };
                return Outcome::Handled;
            }
            _ => return Outcome::Ignored,
        };

        if self.pending.replace {
            self.pending = Pending::default();
            let len = char_len(self.line());
            if self.col < len {
                self.snapshot();
                let row = self.row;
                self.delete_chars(row, self.col, self.col + 1);
                let at = byte_at(&self.lines[row], self.col);
                self.lines[row].insert(at, c);
            }
            return Outcome::Handled;
        }

        if let Some(kind) = self.pending.object.take() {
            let op = self.pending.op.take();
            self.pending = Pending::default();
            if let (Some(op), 'w' | 'W') = (op, c) {
                let (from, to) = self.word_object(c == 'W', kind == 'a');
                self.apply_range(op, self.row, from, to);
            }
            return Outcome::Handled;
        }

        if let Some(d) = c.to_digit(10) {
            if d != 0 || self.pending.count.is_some() {
                self.pending.count = Some(self.pending.count.unwrap_or(0).saturating_mul(10).saturating_add(d as usize));
                return Outcome::Handled;
            }
        }

        if self.pending.g {
            self.pending.g = false;
            let action = match c {
                'g' => {
                    let line = self.pending.count.map(|n| n - 1).unwrap_or(0);
                    return self.motion_linewise_to(line);
                }
                '.' => Some(AppAction::ToggleHidden),
                'p' => Some(AppAction::TogglePreview),
                'x' => Some(AppAction::OpenExternal),
                'y' => Some(AppAction::YankPath),
                '?' => Some(AppAction::Help),
                'R' => Some(AppAction::Reload),
                'd' => Some(AppAction::Drag),
                _ => None,
            };
            self.pending = Pending::default();
            return action.map_or(Outcome::Handled, Outcome::App);
        }

        // Typed h and l walk the tree, as in ranger, lf and yazi; the arrow keys, Backspace,
        // visual mode and a waiting operator (dl, ch) keep them as character motions.
        if matches!(key, Key::Char('h' | 'l')) && !visual && self.pending.op.is_none() {
            self.pending = Pending::default();
            return Outcome::App(if c == 'h' { AppAction::Parent } else { AppAction::Open });
        }

        // Motions.
        if let Some(outcome) = self.motion_key(c) {
            return outcome;
        }

        // Operators.
        let op = match c {
            'd' => Some(Op::Delete),
            'c' => Some(Op::Change),
            'y' => Some(Op::Yank),
            _ => None,
        };
        if let Some(op) = op {
            if visual {
                self.pending = Pending::default();
                self.visual_op(op);
                return Outcome::Handled;
            }
            match self.pending.op {
                Some(held) if held == op => {
                    let n = self.pending.count();
                    self.pending = Pending::default();
                    let last = (self.row + n - 1).min(self.lines.len() - 1);
                    self.linewise_op(op, self.row, last);
                }
                Some(_) => self.pending = Pending::default(),
                None => self.pending.op = Some(op),
            }
            return Outcome::Handled;
        }
        if self.pending.op.is_some() && (c == 'i' || c == 'a') {
            self.pending.object = Some(c);
            return Outcome::Handled;
        }

        let n = self.pending.count();
        let op_pending = self.pending.op.is_some();
        self.pending = Pending::default();
        if op_pending {
            return Outcome::Handled;
        }
        if !visual {
            let app = match c {
                '-' => Some(AppAction::Parent),
                '_' => Some(AppAction::StartDir),
                '~' => Some(AppAction::Home),
                _ => None,
            };
            if let Some(app) = app {
                return Outcome::App(app);
            }
        }
        match c {
            ':' => self.cmdline = Some((':', String::new())),
            '/' => self.cmdline = Some(('/', String::new())),
            'n' | 'N' => {
                if let Some(needle) = self.last_search.clone() {
                    self.search(&needle, c == 'N');
                }
            }
            'g' => self.pending.g = true,
            'i' if !visual => self.enter_insert(),
            'a' if !visual => {
                self.enter_insert();
                self.col += 1;
            }
            'I' if !visual => {
                self.enter_insert();
                self.col = 0;
            }
            'A' if !visual => {
                self.enter_insert();
                self.col = usize::MAX;
            }
            'o' | 'O' if !visual => {
                self.enter_insert();
                let at = if c == 'o' { self.row + 1 } else { self.row };
                self.lines.insert(at, String::new());
                self.row = at;
                self.col = 0;
                self.changed();
            }
            'v' | 'V' => {
                let target = if c == 'v' { Mode::Visual } else { Mode::VisualLine };
                if self.mode == target {
                    self.mode = Mode::Normal;
                } else {
                    if !visual {
                        self.anchor = (self.row, self.col);
                    }
                    self.mode = target;
                }
            }
            'x' if visual => self.visual_op(Op::Delete),
            'x' => {
                let to = (self.col + n).min(char_len(self.line()));
                if self.col < to {
                    self.apply_range(Op::Delete, self.row, self.col, to);
                }
            }
            'X' if !visual => {
                let from = self.col.saturating_sub(n).max(self.min_col(self.row));
                if from < self.col {
                    self.apply_range(Op::Delete, self.row, from, self.col);
                    self.col = from;
                }
            }
            'D' if !visual => {
                let len = char_len(self.line());
                self.apply_range(Op::Delete, self.row, self.col, len);
            }
            'C' if !visual => {
                let len = char_len(self.line());
                self.apply_range(Op::Change, self.row, self.col, len);
            }
            'S' if !visual => self.linewise_op(Op::Change, self.row, self.row),
            'Y' if !visual => self.linewise_op(Op::Yank, self.row, self.row),
            'r' if !visual => self.pending.replace = true,
            'p' | 'P' => {
                if visual {
                    let register = self.register.clone();
                    self.visual_op(Op::Delete);
                    self.register = register;
                    self.paste(false);
                } else {
                    for _ in 0..n {
                        self.paste(c == 'p');
                    }
                }
            }
            'u' if !visual => self.undo_(),
            'J' if !visual => {
                if self.row + 1 < self.lines.len() && self.min_col(self.row + 1) == 0 {
                    self.snapshot();
                    let next = self.lines.remove(self.row + 1);
                    self.col = char_len(self.line());
                    let row = self.row;
                    self.lines[row].push(' ');
                    self.lines[row].push_str(next.trim_start());
                    self.changed();
                }
            }
            _ => {}
        }
        Outcome::Handled
    }

    /// Moves for a motion key, or applies a pending operator over it.
    fn motion_key(&mut self, c: char) -> Option<Outcome> {
        let n = self.pending.count();
        let (row, col) = (self.row, self.col);
        let (target, linewise, inclusive) = match c {
            'h' => ((row, col.saturating_sub(n)), false, false),
            'l' => ((row, col + n), false, false),
            'j' => ((row + n, col), true, false),
            'k' => ((row.saturating_sub(n), col), true, false),
            '0' => ((row, 0), false, false),
            '^' => {
                let first = self.lines[row].chars().position(|c| !c.is_whitespace()).unwrap_or(0);
                ((row, first), false, false)
            }
            '$' => ((row, char_len(&self.lines[row]).saturating_sub(1)), false, true),
            'G' => {
                let line = self.pending.count.map(|n| n - 1).unwrap_or(usize::MAX);
                return Some(self.motion_linewise_to(line));
            }
            'w' | 'W' => {
                let mut at = (row, col);
                for _ in 0..n {
                    at = self.word_forward(at.0, at.1, c == 'W');
                }
                // `cw` changes to the end of the word, as vim does; any operator stops at the line.
                if self.pending.op.is_some() {
                    if self.pending.op == Some(Op::Change) && !self.lines[row].chars().nth(col).is_some_and(char::is_whitespace) {
                        let mut end = (row, col);
                        for _ in 0..n {
                            end = self.word_end(end.0, end.1, c == 'W');
                        }
                        ((end.0, end.1), false, true)
                    } else if at.0 != row {
                        ((row, char_len(&self.lines[row])), false, false)
                    } else {
                        (at, false, false)
                    }
                } else {
                    (at, false, false)
                }
            }
            'b' | 'B' => {
                let mut at = (row, col);
                for _ in 0..n {
                    at = self.word_back(at.0, at.1, c == 'B');
                }
                (at, false, false)
            }
            'e' | 'E' => {
                let mut at = (row, col);
                for _ in 0..n {
                    at = self.word_end(at.0, at.1, c == 'E');
                }
                (at, false, true)
            }
            _ => return None,
        };
        let op = self.pending.op.take();
        self.pending = Pending::default();
        let target = (target.0.min(self.lines.len() - 1), target.1);
        match op {
            None => {
                self.row = target.0;
                self.col = if linewise { self.col } else { target.1 };
            }
            Some(op) if linewise => {
                let (a, b) = (row.min(target.0), row.max(target.0));
                self.linewise_op(op, a, b);
            }
            Some(op) => {
                if target.0 != row {
                    return Some(Outcome::Handled);
                }
                let (a, b) = if target.1 < col { (target.1, col) } else { (col, target.1 + usize::from(inclusive)) };
                let b = b.min(char_len(&self.lines[row]));
                let a = a.max(self.min_col(row));
                if a < b {
                    self.apply_range(op, row, a, b);
                }
            }
        }
        Some(Outcome::Handled)
    }

    fn motion_linewise_to(&mut self, line: usize) -> Outcome {
        let line = line.min(self.lines.len() - 1);
        let op = self.pending.op.take();
        self.pending = Pending::default();
        match op {
            None => {
                self.row = line;
                self.col = 0;
            }
            Some(op) => {
                let (a, b) = (self.row.min(line), self.row.max(line));
                self.linewise_op(op, a, b);
            }
        }
        Outcome::Handled
    }

    fn char_at(&self, row: usize, col: usize) -> Option<char> {
        self.lines[row].chars().nth(col)
    }

    fn word_forward(&self, row: usize, col: usize, big: bool) -> (usize, usize) {
        let len = char_len(&self.lines[row]);
        let mut c = col;
        if let Some(ch) = self.char_at(row, c) {
            let start = class(ch, big);
            while c < len && class(self.char_at(row, c).unwrap(), big) == start && start != Class::Space {
                c += 1;
            }
        }
        while c < len && self.char_at(row, c).is_some_and(char::is_whitespace) {
            c += 1;
        }
        if c >= len && row + 1 < self.lines.len() {
            let next = row + 1;
            let min = self.min_col(next);
            let mut c = min;
            while self.char_at(next, c).is_some_and(char::is_whitespace) {
                c += 1;
            }
            return (next, c);
        }
        (row, c.min(len.saturating_sub(1)))
    }

    fn word_back(&self, row: usize, col: usize, big: bool) -> (usize, usize) {
        let min = self.min_col(row);
        if col <= min {
            if row == 0 {
                return (row, min);
            }
            let prev = row - 1;
            let len = char_len(&self.lines[prev]);
            return self.word_back(prev, len, big);
        }
        let mut c = col;
        while c > min && self.char_at(row, c - 1).is_some_and(char::is_whitespace) {
            c -= 1;
        }
        if c > min {
            let k = class(self.char_at(row, c - 1).unwrap(), big);
            while c > min && class(self.char_at(row, c - 1).unwrap(), big) == k {
                c -= 1;
            }
        }
        (row, c)
    }

    fn word_end(&self, row: usize, col: usize, big: bool) -> (usize, usize) {
        let len = char_len(&self.lines[row]);
        let mut c = col + 1;
        while c < len && self.char_at(row, c).is_some_and(char::is_whitespace) {
            c += 1;
        }
        if c >= len {
            return (row, len.saturating_sub(1));
        }
        let k = class(self.char_at(row, c).unwrap(), big);
        while c + 1 < len && class(self.char_at(row, c + 1).unwrap(), big) == k {
            c += 1;
        }
        (row, c)
    }

    /// `iw`/`aw` on the cursor's line, as a char range.
    fn word_object(&self, big: bool, around: bool) -> (usize, usize) {
        let row = self.row;
        let len = char_len(&self.lines[row]);
        let min = self.min_col(row);
        let Some(ch) = self.char_at(row, self.col) else { return (self.col, self.col) };
        let k = class(ch, big);
        let mut a = self.col;
        while a > min && class(self.char_at(row, a - 1).unwrap(), big) == k {
            a -= 1;
        }
        let mut b = self.col + 1;
        while b < len && class(self.char_at(row, b).unwrap(), big) == k {
            b += 1;
        }
        if around {
            while b < len && self.char_at(row, b).is_some_and(char::is_whitespace) {
                b += 1;
            }
        }
        (a, b)
    }

    fn apply_range(&mut self, op: Op, row: usize, from: usize, to: usize) {
        let line = &self.lines[row];
        let text: String = line.chars().skip(from).take(to - from).collect();
        self.register = Some(Register { text, linewise: false });
        match op {
            Op::Yank => self.col = from,
            Op::Delete | Op::Change => {
                self.snapshot();
                self.delete_chars(row, from, to);
                self.row = row;
                self.col = from;
                if op == Op::Change {
                    self.mode = Mode::Insert;
                }
            }
        }
    }

    fn linewise_op(&mut self, op: Op, first: usize, last: usize) {
        let text = self.lines[first..=last].join("\n") + "\n";
        self.register = Some(Register { text, linewise: true });
        match op {
            Op::Yank => {
                self.row = first;
            }
            Op::Delete => {
                self.snapshot();
                self.lines.drain(first..=last);
                if self.lines.is_empty() {
                    self.lines.push(String::new());
                }
                self.row = first.min(self.lines.len() - 1);
                self.col = 0;
                self.changed();
            }
            Op::Change => {
                self.snapshot();
                self.lines.drain(first..=last);
                self.lines.insert(first, String::new());
                self.row = first;
                self.col = 0;
                self.mode = Mode::Insert;
                self.changed();
            }
        }
    }

    fn visual_op(&mut self, op: Op) {
        let linewise = self.mode == Mode::VisualLine;
        let (start, end) = self.ordered();
        self.mode = Mode::Normal;
        if linewise || start.0 != end.0 {
            self.linewise_op(op, start.0, end.0);
        } else {
            let to = (end.1 + 1).min(char_len(&self.lines[start.0]));
            let from = start.1.max(self.min_col(start.0));
            if from < to {
                self.apply_range(op, start.0, from, to);
            }
        }
    }

    fn paste(&mut self, after: bool) {
        let Some(register) = self.register.clone() else { return };
        self.snapshot();
        if register.linewise {
            let lines: Vec<String> = register.text.lines().map(str::to_owned).collect();
            // An empty buffer is one empty line: replace it rather than leave a blank line.
            let empty = self.lines.len() == 1 && self.lines[0].is_empty();
            let at = if empty { 0 } else if after { self.row + 1 } else { self.row };
            if empty {
                self.lines.clear();
            }
            for (i, line) in lines.into_iter().enumerate() {
                self.lines.insert(at + i, line);
            }
            self.row = at;
            self.col = 0;
        } else {
            let row = self.row;
            let len = char_len(&self.lines[row]);
            let col = if after && len > 0 { (self.col + 1).min(len) } else { self.col };
            let at = byte_at(&self.lines[row], col);
            self.lines[row].insert_str(at, &register.text);
            self.col = col + char_len(&register.text).saturating_sub(1);
        }
        self.changed();
    }

    fn undo_(&mut self) {
        if let Some(snap) = self.undo.pop() {
            self.redo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
            self.lines = snap.lines;
            self.row = snap.row;
            self.col = snap.col;
            self.changed();
        }
    }

    fn redo_(&mut self) {
        if let Some(snap) = self.redo.pop() {
            self.undo.push(Snap { lines: self.lines.clone(), row: self.row, col: self.col });
            self.lines = snap.lines;
            self.row = snap.row;
            self.col = snap.col;
            self.changed();
        }
    }

    fn search(&mut self, needle: &str, backward: bool) {
        let count = self.lines.len();
        for step in 1..=count {
            let row = if backward { (self.row + count - step % count) % count } else { (self.row + step) % count };
            let line = &self.lines[row];
            let min = byte_at(line, (self.protect)(line));
            if let Some(i) = line[min..].to_lowercase().find(&needle.to_lowercase()) {
                self.row = row;
                self.col = line[..min + i].chars().count();
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::split_id;

    fn protect(line: &str) -> usize {
        match split_id(line) {
            (Some(_), rest) => line[..line.len() - rest.len()].chars().count(),
            _ => 0,
        }
    }

    fn ed(text: &str) -> Editor {
        Editor::new(text, protect)
    }

    fn keys(e: &mut Editor, keys: &str) -> Vec<Outcome> {
        keys.chars().map(|c| e.key(Key::Char(c), false)).filter(|o| *o != Outcome::Handled).collect()
    }

    fn esc(e: &mut Editor) {
        e.key(Key::Esc, false);
    }

    #[test]
    fn cursor_stays_out_of_the_id() {
        let mut e = ed("/001 alpha\n/002 beta\n");
        assert_eq!(e.cursor(), (0, 5));
        keys(&mut e, "0");
        assert_eq!(e.cursor(), (0, 5));
        keys(&mut e, "hhhIx");
        esc(&mut e);
        assert_eq!(e.lines()[0], "/001 xalpha");
        keys(&mut e, "bb");
        assert_eq!(e.cursor().1, 5);
    }

    #[test]
    fn dd_p_moves_a_line_and_survives_set_text() {
        let mut e = ed("/001 a\n/002 b\n/003 c\n");
        keys(&mut e, "jdd");
        assert_eq!(e.text(), "/001 a\n/003 c\n");
        e.set_text("/009 x\n");
        keys(&mut e, "p");
        assert_eq!(e.text(), "/009 x\n/002 b\n");
        e.set_text("");
        keys(&mut e, "p");
        assert_eq!(e.text(), "/002 b\n", "pasting into an empty buffer leaves no blank line");
    }

    #[test]
    fn rename_with_cw_ciw_and_a() {
        let mut e = ed("/001 old-name.txt\n");
        keys(&mut e, "cwnew");
        esc(&mut e);
        assert_eq!(e.lines()[0], "/001 new-name.txt");
        keys(&mut e, "$bciwmd");
        esc(&mut e);
        assert_eq!(e.lines()[0], "/001 new-name.md");
        keys(&mut e, "A2");
        esc(&mut e);
        assert_eq!(e.lines()[0], "/001 new-name.md2");
        keys(&mut e, "uu");
        assert_eq!(e.lines()[0], "/001 new-name.txt");
        e.key(Key::Char('r'), true);
        assert_eq!(e.lines()[0], "/001 new-name.md");
    }

    #[test]
    fn o_adds_new_lines_and_counts_repeat() {
        let mut e = ed("/001 a\n/002 b\n/003 c\n/004 d\n");
        keys(&mut e, "onew/");
        esc(&mut e);
        assert_eq!(e.lines()[1], "new/");
        keys(&mut e, "gg2dd");
        assert_eq!(e.text(), "/002 b\n/003 c\n/004 d\n");
        keys(&mut e, "Vjd");
        assert_eq!(e.text(), "/004 d\n");
        keys(&mut e, "P");
        assert_eq!(e.text(), "/002 b\n/003 c\n/004 d\n");
    }

    #[test]
    fn h_and_l_walk_the_tree_only_in_idle_normal_mode() {
        let mut e = ed("/001 abc\n");
        assert_eq!(keys(&mut e, "3l"), [Outcome::App(AppAction::Open)]);
        assert_eq!(keys(&mut e, "$"), []);
        assert_eq!(e.key(Key::Left, false), Outcome::Handled, "arrows still move the cursor");
        assert_eq!(e.cursor().1, 6, "on b, after the hidden id");
        assert_eq!(keys(&mut e, "dl"), [], "an operator takes l as a motion");
        assert_eq!(e.text(), "/001 ac\n");
        assert_eq!(keys(&mut e, "vh"), [], "visual mode keeps h as a motion");
        e.key(Key::Esc, false);
        assert_eq!(keys(&mut e, "Ahl"), [], "insert mode types h and l");
        e.key(Key::Esc, false);
        assert_eq!(e.text(), "/001 achl\n");
        assert_eq!(keys(&mut e, "h"), [Outcome::App(AppAction::Parent)]);
    }

    #[test]
    fn oil_keys_and_command_line() {
        let mut e = ed("/001 a\n");
        assert_eq!(keys(&mut e, "-"), [Outcome::App(AppAction::Parent)]);
        assert_eq!(keys(&mut e, "g."), [Outcome::App(AppAction::ToggleHidden)]);
        assert_eq!(keys(&mut e, "gd"), [Outcome::App(AppAction::Drag)]);
        assert_eq!(keys(&mut e, "d-"), [], "an operator is waiting, so - is not the parent");
        assert_eq!(e.key(Key::Enter, false), Outcome::App(AppAction::Open));
        assert_eq!(keys(&mut e, "h"), [Outcome::App(AppAction::Parent)]);
        assert_eq!(keys(&mut e, "l"), [Outcome::App(AppAction::Open)]);
        keys(&mut e, ":wq");
        assert_eq!(e.cmdline().as_deref(), Some(":wq"));
        assert_eq!(e.key(Key::Enter, false), Outcome::App(AppAction::Command("wq".into())));
        e.key(Key::Char('i'), false);
        assert_eq!(e.key(Key::Char('s'), true), Outcome::App(AppAction::Save));
        assert_eq!(e.mode(), Mode::Normal);
    }

    #[test]
    fn search_skips_ids() {
        let mut e = ed("/001 apple\n/002 banana\n/003 cherry\n");
        keys(&mut e, "/an");
        e.key(Key::Enter, false);
        assert_eq!(e.cursor(), (1, 6));
        keys(&mut e, "/00");
        e.key(Key::Enter, false);
        assert_eq!(e.cursor(), (1, 6), "ids are not searched");
    }

    #[test]
    fn insert_enter_and_backspace() {
        let mut e = ed("");
        keys(&mut e, "ia");
        e.key(Key::Enter, false);
        keys(&mut e, "b");
        assert_eq!(e.text(), "a\nb\n");
        e.key(Key::Backspace, false);
        e.key(Key::Backspace, false);
        assert_eq!(e.text(), "a\n");
        let mut e = ed("/001 a\n/002 b\n");
        keys(&mut e, "jI");
        e.key(Key::Backspace, false);
        assert_eq!(e.text(), "/001 a\n/002 b\n", "backspace never eats an id or joins id lines");
    }
}
