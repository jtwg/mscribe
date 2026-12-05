//! A Vim engine that works on plain text.
//!
//! The engine knows nothing about the UI. It receives a key, the document
//! text and the cursor, and returns an [`Outcome`]: at most one text edit,
//! where the cursor goes, and commands such as undo or save for the host to
//! carry out. That keeps every command testable without a window.
//!
//! Written for mscribe; not derived from Vim or Zed source.

pub mod history;
pub mod pattern;
pub mod text;

use std::ops::Range;

use text as t;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Esc,
    Enter,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    /// Shift- or Option-arrow: a word at a time (command line only).
    WordLeft,
    WordRight,
    Home,
    End,
    /// Forward delete.
    Delete,
}

/// What the host must know about the document when a key arrives.
pub struct Ctx<'a> {
    pub text: &'a str,
    pub cursor: usize,
    /// Visible lines, for Ctrl-D / Ctrl-U.
    pub page_lines: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Undo this many changes.
    Undo(usize),
    Redo(usize),
    Save,
    Quit,
    ForceQuit,
    SaveQuit,
    /// Ctrl-G: show the file's name, state and position.
    FileInfo,
    /// Ctrl-W h / l / w: move to another side of a split window.
    FocusSide(Side),
    /// Ctrl-W v: split the window.
    SplitRight,
}

/// Where Ctrl-W moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    /// The other side (w, W, p: with two sides they're the same).
    Other,
}

/// Ctrl-G's message, as Vim shows it (with no ruler):
/// `"notes.md" [Modified] line 54 of 120 --45%-- col 3`. `line` and `col`
/// count from 1; `col` counts characters.
pub fn file_info(name: Option<&str>, modified: bool, line: usize, col: usize, lines: usize) -> String {
    let name = name.map_or_else(|| "[No Name]".to_string(), |n| format!("\"{n}\""));
    let modified = if modified { " [Modified]" } else { "" };
    let lines = lines.max(1);
    format!("{name}{modified} line {line} of {lines} --{}%-- col {col}", line * 100 / lines)
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// False when the key should go to the editor as normal typing.
    pub handled: bool,
    /// Replace this range (in the text before the edit) with this string.
    pub edit: Option<(Range<usize>, String)>,
    /// New cursor, in the text after the edit.
    pub cursor: Option<usize>,
    pub command: Option<Command>,
    pub message: Option<String>,
}

impl Outcome {
    fn handled() -> Self {
        Self { handled: true, ..Default::default() }
    }
    fn at(cursor: usize) -> Self {
        Self { handled: true, cursor: Some(cursor), ..Default::default() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
}

impl Operator {
    fn from_char(c: char) -> Option<Self> {
        Some(match c {
            'd' => Operator::Delete,
            'c' => Operator::Change,
            'y' => Operator::Yank,
            '>' => Operator::Indent,
            '<' => Operator::Outdent,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordForward(bool),
    WordBack(bool),
    WordEnd(bool),
    LineStart,
    FirstNonBlank,
    LineEnd,
    FileStart,
    FileEnd,
    ParagraphForward,
    ParagraphBack,
    Find { ch: char, forward: bool, till: bool },
    RepeatFind { reverse: bool },
    Bracket,
    SearchNext { reverse: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    None,
    Operator(Operator),
    G(Option<Operator>),
    Find {
        forward: bool,
        till: bool,
        op: Option<Operator>,
    },
    Replace,
    TextObject {
        op: Operator,
        inner: bool,
    },
    VisualTextObject {
        inner: bool,
    },
    /// Ctrl-W, waiting for which window command.
    Window,
}

#[derive(Clone, Debug, Default)]
struct Register {
    text: String,
    linewise: bool,
}

#[derive(Clone, Debug)]
struct CommandLine {
    prefix: char,
    text: String,
    /// Byte offset of the cursor in `text`.
    cursor: usize,
    /// While browsing history: the entry shown, and what was typed before.
    browsing: Option<(usize, String)>,
}

impl CommandLine {
    fn new(prefix: char, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { prefix, cursor: text.len(), text, browsing: None }
    }

    fn set_text(&mut self, text: String) {
        self.cursor = text.len();
        self.text = text;
    }

    /// Start of the word before the cursor, for Ctrl-W and word-left.
    fn word_start_before(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        match trimmed.chars().next_back() {
            None => 0,
            Some(last) => {
                let same = |c: char| is_word(c) == is_word(last) && !c.is_whitespace();
                trimmed.char_indices().rev().take_while(|(_, c)| same(*c)).last().map_or(0, |(i, _)| i)
            }
        }
    }

    /// End of the word after the cursor, for word-right.
    fn word_end_after(&self) -> usize {
        let after = &self.text[self.cursor..];
        let lead = after.len() - after.trim_start().len();
        let rest = &after[lead..];
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let len = match rest.chars().next() {
            None => 0,
            Some(first) => rest
                .char_indices()
                .find(|(_, c)| c.is_whitespace() || is_word(*c) != is_word(first))
                .map_or(rest.len(), |(i, _)| i),
        };
        self.cursor + lead + len
    }
}

/// Most entries kept per history, like Vim's default 'history' of 200.
const HISTORY_LIMIT: usize = 200;

pub struct Vim {
    pub mode: Mode,
    pending: Pending,
    count: Option<usize>,
    op_count: Option<usize>,
    /// Column to aim for when moving up and down; usize::MAX = line end.
    want_col: Option<usize>,
    register: Register,
    last_find: Option<(char, bool, bool)>,
    last_search: Option<(String, bool)>,
    command_line: Option<CommandLine>,
    anchor: usize,
    /// Lines of the last Visual selection, for `'<,'>` ranges.
    last_visual: Option<(usize, usize)>,
    /// Past `:` commands and `/` `?` searches, oldest first.
    pub ex_history: Vec<String>,
    pub search_history: Vec<String>,
    /// Spaces added or removed by `>` and `<`.
    pub shift_width: usize,
}

impl Default for Vim {
    fn default() -> Self {
        Self {
            mode: Mode::Normal,
            pending: Pending::None,
            count: None,
            op_count: None,
            want_col: None,
            register: Register::default(),
            last_find: None,
            last_search: None,
            command_line: None,
            anchor: 0,
            last_visual: None,
            ex_history: Vec::new(),
            search_history: Vec::new(),
            shift_width: 2,
        }
    }
}

/// `text` with `range` replaced by `with`.
fn splice(text: &str, range: &Range<usize>, with: &str) -> String {
    let mut s = String::with_capacity(text.len() + with.len());
    s.push_str(&text[..range.start]);
    s.push_str(with);
    s.push_str(&text[range.end..]);
    s
}

/// The single edit that turns `old` into `new`: trims the common prefix and
/// suffix, kept on character boundaries.
pub fn diff_edit(old: &str, new: &str) -> (Range<usize>, String) {
    let mut pre = old.bytes().zip(new.bytes()).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(pre) || !new.is_char_boundary(pre) {
        pre -= 1;
    }
    let max_suf = old.len().min(new.len()) - pre;
    let mut suf = old.bytes().rev().zip(new.bytes().rev()).take(max_suf).take_while(|(a, b)| a == b).count();
    while !old.is_char_boundary(old.len() - suf) || !new.is_char_boundary(new.len() - suf) {
        suf -= 1;
    }
    (pre..old.len() - suf, new[pre..new.len() - suf].to_string())
}

impl Vim {
    /// The `:` or `/` line being typed, for the status bar.
    pub fn command_line(&self) -> Option<String> {
        self.command_line.as_ref().map(|c| format!("{}{}", c.prefix, c.text))
    }

    /// The command line split at its cursor: (prefix and text before the
    /// cursor, text after it).
    pub fn command_line_parts(&self) -> Option<(String, String)> {
        self.command_line
            .as_ref()
            .map(|c| (format!("{}{}", c.prefix, &c.text[..c.cursor]), c.text[c.cursor..].to_string()))
    }

    /// Keys typed so far for an unfinished command, e.g. `2d`.
    pub fn pending_keys(&self) -> String {
        let mut s = String::new();
        if let Some(n) = self.count {
            s.push_str(&n.to_string());
        }
        let op = |o: Operator| match o {
            Operator::Delete => 'd',
            Operator::Change => 'c',
            Operator::Yank => 'y',
            Operator::Indent => '>',
            Operator::Outdent => '<',
        };
        match self.pending {
            Pending::None => {}
            Pending::Window => s.push_str("^W"),
            Pending::Operator(o) => s.push(op(o)),
            Pending::G(o) => {
                if let Some(o) = o {
                    s.push(op(o));
                }
                s.push('g');
            }
            Pending::Find { forward, till, op: o } => {
                if let Some(o) = o {
                    s.push(op(o));
                }
                s.push(match (forward, till) {
                    (true, false) => 'f',
                    (false, false) => 'F',
                    (true, true) => 't',
                    (false, true) => 'T',
                });
            }
            Pending::Replace => s.push('r'),
            Pending::TextObject { op: o, inner } => {
                s.push(op(o));
                s.push(if inner { 'i' } else { 'a' });
            }
            Pending::VisualTextObject { inner } => s.push(if inner { 'i' } else { 'a' }),
        }
        if let Some(n) = self.op_count {
            s.push_str(&n.to_string());
        }
        s
    }

    /// The selection to show in Visual modes: (anchor, head) as a byte range
    /// and whether the head is before the anchor.
    pub fn visual_selection(&self, text: &str, cursor: usize) -> Option<(Range<usize>, bool)> {
        let (a, c) = (self.anchor.min(text.len()), cursor.min(text.len()));
        let (lo, hi) = (a.min(c), a.max(c));
        match self.mode {
            Mode::Visual => Some((lo..t::next(text, hi).min(text.len()), c < a)),
            Mode::VisualLine => Some((t::line_start(text, lo)..(t::line_end(text, hi) + 1).min(text.len()), c < a)),
            _ => None,
        }
    }

    /// Forget a half-typed command (an operator, a count, a `g`…), as Esc
    /// would, without changing mode: the editor went off screen.
    pub fn cancel_pending(&mut self) {
        self.reset_pending();
    }

    fn reset_pending(&mut self) {
        self.pending = Pending::None;
        self.count = None;
        self.op_count = None;
    }

    fn take_count(&mut self) -> usize {
        let n = self.count.unwrap_or(1) * self.op_count.unwrap_or(1);
        self.count = None;
        self.op_count = None;
        n
    }

    pub fn handle(&mut self, key: Key, ctx: &Ctx) -> Outcome {
        if self.command_line.is_some() {
            return self.handle_command_line(key, ctx);
        }
        match self.mode {
            Mode::Insert => self.handle_insert(key, ctx),
            Mode::Normal => self.handle_normal(key, ctx),
            Mode::Visual | Mode::VisualLine => self.handle_visual(key, ctx),
        }
    }

    fn handle_insert(&mut self, key: Key, ctx: &Ctx) -> Outcome {
        match key {
            Key::Esc => {
                self.mode = Mode::Normal;
                let c = ctx.cursor;
                let c = if c > t::line_start(ctx.text, c) { t::prev(ctx.text, c) } else { c };
                Outcome::at(t::clamp_normal(ctx.text, c))
            }
            _ => Outcome::default(),
        }
    }

    // ---- Command line ----------------------------------------------------

    fn handle_command_line(&mut self, key: Key, ctx: &Ctx) -> Outcome {
        let cl = self.command_line.as_mut().unwrap();
        let prev = |cl: &CommandLine| t::prev(&cl.text, cl.cursor);
        let next = |cl: &CommandLine| t::next(&cl.text, cl.cursor);
        match key {
            Key::Esc | Key::Ctrl('c') => {
                self.command_line = None;
                Outcome::handled()
            }
            Key::Backspace | Key::Ctrl('h') => {
                cl.browsing = None;
                if cl.text.is_empty() {
                    // Backspace on an empty line closes it, as in Vim.
                    self.command_line = None;
                } else if cl.cursor > 0 {
                    let p = prev(cl);
                    cl.text.replace_range(p..cl.cursor, "");
                    cl.cursor = p;
                }
                Outcome::handled()
            }
            Key::Delete => {
                cl.browsing = None;
                if cl.cursor < cl.text.len() {
                    let n = next(cl);
                    cl.text.replace_range(cl.cursor..n, "");
                }
                Outcome::handled()
            }
            Key::Ctrl('w') => {
                cl.browsing = None;
                let s = cl.word_start_before();
                cl.text.replace_range(s..cl.cursor, "");
                cl.cursor = s;
                Outcome::handled()
            }
            Key::Ctrl('u') => {
                cl.browsing = None;
                cl.text.replace_range(..cl.cursor, "");
                cl.cursor = 0;
                Outcome::handled()
            }
            Key::Left => {
                cl.cursor = prev(cl);
                Outcome::handled()
            }
            Key::Right => {
                cl.cursor = next(cl);
                Outcome::handled()
            }
            Key::WordLeft => {
                cl.cursor = cl.word_start_before();
                Outcome::handled()
            }
            Key::WordRight => {
                cl.cursor = cl.word_end_after();
                Outcome::handled()
            }
            Key::Home | Key::Ctrl('b') => {
                cl.cursor = 0;
                Outcome::handled()
            }
            Key::End | Key::Ctrl('e') => {
                cl.cursor = cl.text.len();
                Outcome::handled()
            }
            Key::Char(c) => {
                cl.browsing = None;
                cl.text.insert(cl.cursor, c);
                cl.cursor += c.len_utf8();
                Outcome::handled()
            }
            Key::Up | Key::Down => {
                let history = if cl.prefix == ':' { &self.ex_history } else { &self.search_history };
                let (at, typed) = cl.browsing.clone().unwrap_or((history.len(), cl.text.clone()));
                let found = if key == Key::Up {
                    history[..at].iter().rposition(|h| h.starts_with(&typed))
                } else {
                    history.iter().skip(at + 1).position(|h| h.starts_with(&typed)).map(|i| i + at + 1)
                };
                match found {
                    Some(i) => {
                        cl.set_text(history[i].clone());
                        cl.browsing = Some((i, typed));
                    }
                    // Past the newest entry: back to what was typed.
                    None if key == Key::Down => {
                        cl.set_text(typed);
                        cl.browsing = None;
                    }
                    None => {}
                }
                Outcome::handled()
            }
            Key::Enter => {
                let cl = self.command_line.take().unwrap();
                let history = if cl.prefix == ':' { &mut self.ex_history } else { &mut self.search_history };
                let entry = cl.text.trim().to_string();
                if !entry.is_empty() {
                    history.retain(|h| *h != entry);
                    history.push(entry);
                    if history.len() > HISTORY_LIMIT {
                        history.remove(0);
                    }
                }
                match cl.prefix {
                    ':' => self.run_ex(cl.text.trim(), ctx),
                    p => {
                        let forward = p == '/';
                        let needle = if cl.text.is_empty() {
                            self.last_search.as_ref().map(|s| s.0.clone()).unwrap_or_default()
                        } else {
                            cl.text
                        };
                        self.last_search = Some((needle.clone(), forward));
                        let re = match pattern::compile(&needle) {
                            Ok(re) => re,
                            Err(e) => return Outcome { message: Some(e), ..Outcome::handled() },
                        };
                        match pattern::find(ctx.text, ctx.cursor, &re, forward) {
                            Some(pos) => Outcome::at(pos),
                            None => {
                                Outcome { message: Some(format!("Pattern not found: {needle}")), ..Outcome::handled() }
                            }
                        }
                    }
                }
            }
            // Everything else is swallowed while the command line is open.
            Key::Ctrl(_) => Outcome::handled(),
        }
    }

    /// Parse a line address (`.`, `$`, `12`, `'<`, `'>`, with `+N`/`-N`
    /// offsets). Returns the zero-based line and the unparsed rest.
    fn parse_address<'a>(&self, s: &'a str, ctx: &Ctx) -> Result<Option<(usize, &'a str)>, String> {
        let cur = t::line_of(ctx.text, ctx.cursor);
        let last = t::line_count(ctx.text) - 1;
        let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).count();
        let (mut line, mut rest): (i64, &str) = if let Some(r) = s.strip_prefix('.') {
            (cur as i64, r)
        } else if let Some(r) = s.strip_prefix('$') {
            (last as i64, r)
        } else if let Some(r) = s.strip_prefix("'<") {
            (self.last_visual.ok_or("No visual selection")?.0 as i64, r)
        } else if let Some(r) = s.strip_prefix("'>") {
            (self.last_visual.ok_or("No visual selection")?.1 as i64, r)
        } else if digits(s) > 0 {
            let n = digits(s);
            (s[..n].parse::<i64>().unwrap_or(1) - 1, &s[n..])
        } else if s.starts_with('+') || s.starts_with('-') {
            (cur as i64, s)
        } else {
            return Ok(None);
        };
        while let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
            let r = &rest[1..];
            let n = digits(r);
            let amount = if n == 0 { 1 } else { r[..n].parse::<i64>().unwrap_or(0) };
            line += if sign == '+' { amount } else { -amount };
            rest = &r[n..];
        }
        Ok(Some((line.clamp(0, last as i64) as usize, rest)))
    }

    /// Parse `%`, `a`, or `a,b` at the start of an Ex command.
    fn parse_range<'a>(&self, cmd: &'a str, ctx: &Ctx) -> Result<(Option<(usize, usize)>, &'a str), String> {
        if let Some(rest) = cmd.strip_prefix('%') {
            return Ok((Some((0, t::line_count(ctx.text) - 1)), rest));
        }
        let Some((a, rest)) = self.parse_address(cmd, ctx)? else { return Ok((None, cmd)) };
        if let Some(r) = rest.strip_prefix(',') {
            let (b, rest) = self.parse_address(r, ctx)?.ok_or("Invalid range")?;
            return Ok((Some((a.min(b), a.max(b))), rest));
        }
        Ok((Some((a, a)), rest))
    }

    fn run_ex(&mut self, cmd: &str, ctx: &Ctx) -> Outcome {
        let fail = |msg: String| Outcome { message: Some(msg), ..Outcome::handled() };
        let (range, rest) = match self.parse_range(cmd, ctx) {
            Ok(r) => r,
            Err(e) => return fail(e),
        };
        let rest = rest.trim_start();
        if let Some(args) = rest.strip_prefix("substitute").or_else(|| rest.strip_prefix('s')) {
            return self.substitute(range, args, ctx);
        }
        if rest.is_empty() {
            return match range {
                Some((_, line)) => Outcome::at(t::first_non_blank(ctx.text, t::line_start_of(ctx.text, line))),
                None => Outcome::handled(),
            };
        }
        let command = match rest {
            "w" | "write" => Command::Save,
            "q" | "quit" => Command::Quit,
            "q!" | "quit!" => Command::ForceQuit,
            "wq" | "x" | "xit" => Command::SaveQuit,
            "noh" | "nohlsearch" => return Outcome::handled(),
            _ => return fail(format!("Not an editor command: {cmd}")),
        };
        Outcome { command: Some(command), ..Outcome::handled() }
    }

    fn substitute(&mut self, range: Option<(usize, usize)>, args: &str, ctx: &Ctx) -> Outcome {
        let fail = |msg: String| Outcome { message: Some(msg), ..Outcome::handled() };
        let text = ctx.text;
        let mut sub = match pattern::parse_substitute(args) {
            Ok(s) => s,
            Err(e) => return fail(e),
        };
        if sub.pattern.is_empty() || sub.pattern == "\\c" || sub.pattern == "\\C" {
            let flag = sub.pattern.clone();
            match &self.last_search {
                Some((last, _)) => sub.pattern = format!("{flag}{last}"),
                None => return fail("No previous search pattern".into()),
            }
        } else {
            self.last_search = Some((sub.pattern.clone(), true));
        }
        let re = match pattern::compile(&sub.pattern) {
            Ok(re) => re,
            Err(e) => return fail(e),
        };
        let cur = t::line_of(text, ctx.cursor);
        let (a, b) = range.unwrap_or((cur, cur));
        let start = t::line_start_of(text, a);
        let end = t::line_end(text, t::line_start_of(text, b));
        let (block, n, lines, last) = pattern::substitute_lines(&text[start..end], &re, &sub);
        if n == 0 {
            return fail(format!("Pattern not found: {}", sub.pattern));
        }
        let plural = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
        if sub.count_only {
            return fail(format!("{} on {}", plural(n, "match", "matches"), plural(lines, "line", "lines")));
        }
        let new = splice(text, &(start..end), &block);
        let cursor = t::first_non_blank(&new, start + last.unwrap_or(0));
        let message = (n > 1)
            .then(|| format!("{} on {}", plural(n, "substitution", "substitutions"), plural(lines, "line", "lines")));
        Outcome { edit: Some((start..end, block)), cursor: Some(cursor), message, ..Outcome::handled() }
    }

    // ---- Motions ---------------------------------------------------------

    /// Where `motion` takes the cursor, and how an operator should treat
    /// the span. `None` if the motion fails (e.g. `f` finds nothing).
    fn motion(&mut self, motion: Motion, count: usize, raw_count: Option<usize>, ctx: &Ctx) -> Option<(usize, Kind)> {
        let text = ctx.text;
        let c = ctx.cursor;
        let mut keep_col = false;
        let result = match motion {
            Motion::Left => {
                let start = t::line_start(text, c);
                let mut p = c;
                for _ in 0..count {
                    if p > start {
                        p = t::prev(text, p);
                    }
                }
                (p, Kind::Exclusive)
            }
            Motion::Right => {
                let end = t::line_end(text, c);
                let mut p = c;
                for _ in 0..count {
                    if p < end {
                        p = t::next(text, p);
                    }
                }
                (p, Kind::Exclusive)
            }
            Motion::Up | Motion::Down => {
                keep_col = true;
                let line = t::line_of(text, c);
                let target = if matches!(motion, Motion::Up) {
                    line.checked_sub(count)?
                } else {
                    let last = t::line_count(text) - 1;
                    if line == last {
                        return None;
                    }
                    (line + count).min(last)
                };
                let col = *self.want_col.get_or_insert_with(|| t::column(text, c));
                let start = t::line_start_of(text, target);
                let p = if col == usize::MAX {
                    t::clamp_normal(text, t::line_end(text, start))
                } else {
                    t::at_column(text, start, col)
                };
                (p, Kind::Linewise)
            }
            Motion::WordForward(big) => {
                let mut p = c;
                for _ in 0..count {
                    p = t::word_forward(text, p, big);
                }
                (p, Kind::Exclusive)
            }
            Motion::WordBack(big) => {
                let mut p = c;
                for _ in 0..count {
                    p = t::word_back(text, p, big);
                }
                (p, Kind::Exclusive)
            }
            Motion::WordEnd(big) => {
                let mut p = c;
                for _ in 0..count {
                    p = t::word_end(text, p, big);
                }
                (p, Kind::Inclusive)
            }
            Motion::LineStart => (t::line_start(text, c), Kind::Exclusive),
            Motion::FirstNonBlank => (t::first_non_blank(text, c), Kind::Exclusive),
            Motion::LineEnd => {
                keep_col = true;
                self.want_col = Some(usize::MAX);
                let mut p = c;
                for _ in 1..count {
                    let e = t::line_end(text, p);
                    if e < text.len() {
                        p = e + 1;
                    }
                }
                let e = t::line_end(text, p);
                (if e > t::line_start(text, p) { t::prev(text, e) } else { e }, Kind::Inclusive)
            }
            Motion::FileStart => {
                let line = raw_count.map(|n| n.saturating_sub(1)).unwrap_or(0);
                (t::first_non_blank(text, t::line_start_of(text, line)), Kind::Linewise)
            }
            Motion::FileEnd => {
                let line = raw_count.map(|n| n.saturating_sub(1)).unwrap_or(usize::MAX);
                (t::first_non_blank(text, t::line_start_of(text, line)), Kind::Linewise)
            }
            Motion::ParagraphForward => {
                let mut p = c;
                for _ in 0..count {
                    p = t::paragraph_forward(text, p);
                }
                (p, Kind::Exclusive)
            }
            Motion::ParagraphBack => {
                let mut p = c;
                for _ in 0..count {
                    p = t::paragraph_back(text, p);
                }
                (p, Kind::Exclusive)
            }
            Motion::Find { ch, forward, till } => {
                self.last_find = Some((ch, forward, till));
                (t::find_char(text, c, ch, forward, till, count, false)?, Kind::Inclusive)
            }
            Motion::RepeatFind { reverse } => {
                let (ch, forward, till) = self.last_find?;
                let forward = forward != reverse;
                (t::find_char(text, c, ch, forward, till, count, true)?, Kind::Inclusive)
            }
            Motion::Bracket => (t::match_bracket(text, c)?, Kind::Inclusive),
            Motion::SearchNext { reverse } => {
                let (needle, forward) = self.last_search.clone()?;
                let forward = forward != reverse;
                let re = pattern::compile(&needle).ok()?;
                let mut p = c;
                for _ in 0..count {
                    p = pattern::find(text, p, &re, forward)?;
                }
                (p, Kind::Exclusive)
            }
        };
        if !keep_col {
            self.want_col = None;
        }
        Some(result)
    }

    fn motion_for_key(&mut self, key: &Key) -> Option<Motion> {
        Some(match key {
            Key::Char('h') | Key::Backspace | Key::Left => Motion::Left,
            Key::Char('l') | Key::Char(' ') | Key::Right => Motion::Right,
            Key::WordLeft => Motion::WordBack(false),
            Key::WordRight => Motion::WordForward(false),
            Key::Home => Motion::LineStart,
            Key::End => Motion::LineEnd,
            Key::Char('k') | Key::Ctrl('p') | Key::Up => Motion::Up,
            Key::Char('j') | Key::Ctrl('n') | Key::Enter | Key::Down => Motion::Down,
            Key::Char('w') => Motion::WordForward(false),
            Key::Char('W') => Motion::WordForward(true),
            Key::Char('b') => Motion::WordBack(false),
            Key::Char('B') => Motion::WordBack(true),
            Key::Char('e') => Motion::WordEnd(false),
            Key::Char('E') => Motion::WordEnd(true),
            Key::Char('0') => Motion::LineStart,
            Key::Char('^') => Motion::FirstNonBlank,
            Key::Char('$') => Motion::LineEnd,
            Key::Char('G') => Motion::FileEnd,
            Key::Char('}') => Motion::ParagraphForward,
            Key::Char('{') => Motion::ParagraphBack,
            Key::Char(';') => Motion::RepeatFind { reverse: false },
            Key::Char(',') => Motion::RepeatFind { reverse: true },
            Key::Char('%') => Motion::Bracket,
            Key::Char('n') => Motion::SearchNext { reverse: false },
            Key::Char('N') => Motion::SearchNext { reverse: true },
            _ => return None,
        })
    }

    // ---- Operators -------------------------------------------------------

    /// The byte span an operator covers, from the cursor to a motion target.
    fn op_span(text: &str, from: usize, to: usize, kind: Kind) -> (Range<usize>, bool) {
        let (lo, hi) = (from.min(to), from.max(to));
        match kind {
            Kind::Exclusive => (lo..hi, false),
            Kind::Inclusive => (lo..t::next(text, hi).min(text.len()), false),
            Kind::Linewise => (t::line_start(text, lo)..(t::line_end(text, hi) + 1).min(text.len()), true),
        }
    }

    fn apply_operator(&mut self, op: Operator, span: Range<usize>, linewise: bool, ctx: &Ctx) -> Outcome {
        let text = ctx.text;
        let mut span = span;
        let yanked = text[span.clone()].to_string();
        let reg = |s: String| Register { text: if linewise && !s.ends_with('\n') { s + "\n" } else { s }, linewise };
        match op {
            Operator::Yank => {
                self.register = reg(yanked);
                let cursor = if linewise { ctx.cursor.min(span.start.max(ctx.cursor)) } else { span.start };
                Outcome::at(if linewise { ctx.cursor } else { cursor })
            }
            Operator::Delete => {
                self.register = reg(yanked);
                // Deleting the last line(s): also remove the newline before.
                if linewise && span.end == text.len() && !text.ends_with('\n') && span.start > 0 {
                    span.start -= 1;
                }
                let new = splice(text, &span, "");
                let cursor = if linewise {
                    let start = t::line_start(&new, span.start.min(new.len()));
                    t::first_non_blank(&new, start)
                } else {
                    t::clamp_normal(&new, span.start)
                };
                Outcome { edit: Some((span, String::new())), cursor: Some(cursor), ..Outcome::handled() }
            }
            Operator::Change => {
                self.register = reg(yanked);
                self.mode = Mode::Insert;
                if linewise {
                    // Keep one line, with the first line's indentation.
                    let first = span.start;
                    let indent: String =
                        text[first..t::line_end(text, first)].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                    let end =
                        if span.end > span.start && text[..span.end].ends_with('\n') { span.end - 1 } else { span.end };
                    let range = first..end;
                    let cursor = first + indent.len();
                    Outcome { edit: Some((range, indent)), cursor: Some(cursor), ..Outcome::handled() }
                } else {
                    Outcome {
                        edit: Some((span.clone(), String::new())),
                        cursor: Some(span.start),
                        ..Outcome::handled()
                    }
                }
            }
            Operator::Indent | Operator::Outdent => {
                let start = t::line_start(text, span.start);
                let last = if span.end > span.start { t::prev(text, span.end) } else { span.start };
                let end = t::line_end(text, last.max(start));
                let block = &text[start..end];
                let pad = " ".repeat(self.shift_width);
                let lines: Vec<String> = block
                    .split('\n')
                    .map(|l| {
                        if op == Operator::Indent {
                            if l.trim().is_empty() { l.to_string() } else { format!("{pad}{l}") }
                        } else {
                            let strip = l.chars().take(self.shift_width).take_while(|c| *c == ' ').count();
                            let strip = if strip == 0 && l.starts_with('\t') { 1 } else { strip };
                            l[strip..].to_string()
                        }
                    })
                    .collect();
                let new_block = lines.join("\n");
                let new = splice(text, &(start..end), &new_block);
                let cursor = t::first_non_blank(&new, start);
                Outcome { edit: Some((start..end, new_block)), cursor: Some(cursor), ..Outcome::handled() }
            }
        }
    }

    /// Apply a pending operator to a motion.
    fn operate_motion(&mut self, op: Operator, motion: Motion, ctx: &Ctx) -> Outcome {
        let raw = match (self.count, self.op_count) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(1) * b.unwrap_or(1)),
        };
        let count = self.take_count();
        let text = ctx.text;
        // `cw` on a word changes to its end, like `ce`.
        let motion = match (op, motion) {
            (Operator::Change, Motion::WordForward(big))
                if t::char_at(text, ctx.cursor).is_some_and(|c| !c.is_whitespace()) =>
            {
                Motion::WordEnd(big)
            }
            _ => motion,
        };
        // `ce` on the last character of a word must not run into the next one.
        let target = if matches!(motion, Motion::WordEnd(_)) && op == Operator::Change {
            let mut p = ctx.cursor;
            for i in 0..count {
                let n = t::next(text, p);
                let same_word = n < text.len()
                    && t::char_at(text, n).is_some_and(|c| !c.is_whitespace())
                    && t::class(t::char_at(text, n).unwrap(), matches!(motion, Motion::WordEnd(true)))
                        == t::class(t::char_at(text, p).unwrap_or(' '), matches!(motion, Motion::WordEnd(true)));
                p = if i == 0 && !same_word {
                    p
                } else {
                    t::word_end(text, p, matches!(motion, Motion::WordEnd(true)))
                };
            }
            Some((p, Kind::Inclusive))
        } else {
            self.motion(motion, count, raw, ctx)
        };
        let Some((mut to, kind)) = target else {
            return Outcome::handled();
        };
        // `dw` on the last word of a line stops at the line end.
        if matches!(motion, Motion::WordForward(_)) && t::line_of(text, to) != t::line_of(text, ctx.cursor) {
            let end = t::line_end(text, ctx.cursor);
            if end > ctx.cursor {
                to = end;
            }
        }
        let (span, linewise) = Self::op_span(text, ctx.cursor, to, kind);
        self.apply_operator(op, span, linewise, ctx)
    }

    // ---- Text objects ----------------------------------------------------

    fn text_object(&self, ch: char, inner: bool, ctx: &Ctx) -> Option<(Range<usize>, bool)> {
        let text = ctx.text;
        let c = ctx.cursor.min(text.len());
        match ch {
            'w' | 'W' => {
                let big = ch == 'W';
                let start_line = t::line_start(text, c);
                let end_line = t::line_end(text, c);
                if c >= end_line {
                    return None;
                }
                let cls = t::class(t::char_at(text, c)?, big);
                let mut s = c;
                while s > start_line && t::class(t::char_at(text, t::prev(text, s))?, big) == cls {
                    s = t::prev(text, s);
                }
                let mut e = c;
                while e < end_line && t::class(t::char_at(text, e)?, big) == cls {
                    e = t::next(text, e);
                }
                if !inner {
                    let mut e2 = e;
                    while e2 < end_line && t::char_at(text, e2).is_some_and(|c| c == ' ' || c == '\t') {
                        e2 = t::next(text, e2);
                    }
                    if e2 > e {
                        e = e2;
                    } else {
                        while s > start_line
                            && t::char_at(text, t::prev(text, s)).is_some_and(|c| c == ' ' || c == '\t')
                        {
                            s = t::prev(text, s);
                        }
                    }
                }
                Some((s..e, false))
            }
            '"' | '\'' | '`' => {
                let ls = t::line_start(text, c);
                let le = t::line_end(text, c);
                let line = &text[ls..le];
                let quotes: Vec<usize> = line.char_indices().filter(|(_, q)| *q == ch).map(|(i, _)| ls + i).collect();
                let pair = quotes
                    .chunks(2)
                    .find(|p| p.len() == 2 && p[0] <= c && c <= p[1])
                    .or_else(|| quotes.chunks(2).find(|p| p.len() == 2 && p[0] > c))?;
                let (o, cl) = (pair[0], pair[1]);
                Some(if inner { (o + 1..cl, false) } else { (o..cl + 1, false) })
            }
            '(' | ')' | 'b' | '[' | ']' | '{' | '}' | 'B' | '<' | '>' => {
                let (open, close) = match ch {
                    '(' | ')' | 'b' => ('(', ')'),
                    '[' | ']' => ('[', ']'),
                    '<' | '>' => ('<', '>'),
                    _ => ('{', '}'),
                };
                // Search back for the unmatched opener.
                let mut depth = 0i32;
                let mut p = c;
                let o = loop {
                    match t::char_at(text, p) {
                        Some(x) if x == close && p != c => depth += 1,
                        Some(x) if x == open => {
                            if depth == 0 {
                                break p;
                            }
                            depth -= 1;
                        }
                        _ => {}
                    }
                    if p == 0 {
                        return None;
                    }
                    p = t::prev(text, p);
                };
                let mut depth = 0i32;
                let mut q = o;
                let cl = loop {
                    match t::char_at(text, q) {
                        Some(x) if x == open => depth += 1,
                        Some(x) if x == close => {
                            depth -= 1;
                            if depth == 0 {
                                break q;
                            }
                        }
                        None => return None,
                        _ => {}
                    }
                    q = t::next(text, q);
                };
                Some(if inner { (o + 1..cl, false) } else { (o..cl + 1, false) })
            }
            'p' => {
                let blank = |s: usize| text[s..t::line_end(text, s)].trim().is_empty();
                let here = t::line_start(text, c);
                let kind = blank(here);
                let mut s = here;
                while s > 0 && blank(t::line_start(text, s - 1)) == kind {
                    s = t::line_start(text, s - 1);
                }
                let mut e = t::line_end(text, here);
                while e < text.len() && blank(e + 1) == kind {
                    e = t::line_end(text, e + 1);
                }
                if !inner && !kind {
                    while e < text.len() && blank(e + 1) {
                        e = t::line_end(text, e + 1);
                    }
                }
                Some((s..(e + 1).min(text.len()), true))
            }
            _ => None,
        }
    }

    // ---- Normal mode -----------------------------------------------------

    fn handle_normal(&mut self, key: Key, ctx: &Ctx) -> Outcome {
        let text = ctx.text;
        let c = ctx.cursor;

        if key == Key::Esc {
            self.reset_pending();
            return Outcome::handled();
        }

        // Keys that complete a pending command.
        match self.pending {
            Pending::Window => {
                self.reset_pending();
                let command = match key {
                    Key::Char('h') | Key::Ctrl('h') | Key::Left => Command::FocusSide(Side::Left),
                    Key::Char('l') | Key::Ctrl('l') | Key::Right => Command::FocusSide(Side::Right),
                    Key::Char('w' | 'W' | 'p') | Key::Ctrl('w' | 'p') => Command::FocusSide(Side::Other),
                    Key::Char('v') | Key::Ctrl('v') => Command::SplitRight,
                    _ => return Outcome::handled(),
                };
                return Outcome { command: Some(command), ..Outcome::handled() };
            }
            Pending::Replace => {
                self.pending = Pending::None;
                let n = self.take_count();
                let Key::Char(ch) = key else { return Outcome::handled() };
                let end_line = t::line_end(text, c);
                let mut e = c;
                for _ in 0..n {
                    if e >= end_line {
                        return Outcome::handled();
                    }
                    e = t::next(text, e);
                }
                let with: String = std::iter::repeat_n(ch, n).collect();
                let cursor = c + with.len() - ch.len_utf8();
                return Outcome { edit: Some((c..e, with)), cursor: Some(cursor), ..Outcome::handled() };
            }
            Pending::Find { forward, till, op } => {
                self.pending = Pending::None;
                let Key::Char(ch) = key else {
                    self.reset_pending();
                    return Outcome::handled();
                };
                let motion = Motion::Find { ch, forward, till };
                return match op {
                    Some(op) => self.operate_motion(op, motion, ctx),
                    None => self.move_by(motion, ctx),
                };
            }
            Pending::G(op) => {
                self.pending = Pending::None;
                let motion = match key {
                    Key::Char('g') => Motion::FileStart,
                    Key::Char('j') => Motion::Down,
                    Key::Char('k') => Motion::Up,
                    Key::Char('_') => Motion::LineEnd,
                    _ => {
                        self.reset_pending();
                        return Outcome::handled();
                    }
                };
                return match op {
                    Some(op) => self.operate_motion(op, motion, ctx),
                    None => self.move_by(motion, ctx),
                };
            }
            Pending::TextObject { op, inner } => {
                self.pending = Pending::None;
                let Key::Char(ch) = key else {
                    self.reset_pending();
                    return Outcome::handled();
                };
                self.count = None;
                self.op_count = None;
                return match self.text_object(ch, inner, ctx) {
                    Some((span, linewise)) => self.apply_operator(op, span, linewise, ctx),
                    None => Outcome::handled(),
                };
            }
            Pending::VisualTextObject { .. } => unreachable!("only in Visual mode"),
            Pending::None | Pending::Operator(_) => {}
        }

        // Counts. A leading 0 is the line-start motion, not a count.
        if let Key::Char(d @ '0'..='9') = key {
            let digit = d.to_digit(10).unwrap() as usize;
            let slot = if matches!(self.pending, Pending::Operator(_)) { &mut self.op_count } else { &mut self.count };
            if digit != 0 || slot.is_some() {
                *slot = Some(slot.unwrap_or(0).saturating_mul(10).saturating_add(digit).min(99_999));
                return Outcome::handled();
            }
        }

        let op = match self.pending {
            Pending::Operator(op) => Some(op),
            _ => None,
        };

        if let Some(op) = op {
            match key {
                // dd, cc, yy, >>, <<: whole lines.
                Key::Char(ch) if Operator::from_char(ch) == Some(op) => {
                    self.pending = Pending::None;
                    let n = self.take_count();
                    let last = (t::line_of(text, c) + n - 1).min(t::line_count(text) - 1);
                    let end_pos = t::line_start_of(text, last);
                    let (span, _) = Self::op_span(text, c, end_pos, Kind::Linewise);
                    return self.apply_operator(op, span, true, ctx);
                }
                Key::Char(ch @ ('i' | 'a')) => {
                    self.pending = Pending::TextObject { op, inner: ch == 'i' };
                    return Outcome::handled();
                }
                Key::Char(ch @ ('f' | 'F' | 't' | 'T')) => {
                    self.pending =
                        Pending::Find { forward: ch.is_lowercase(), till: ch == 't' || ch == 'T', op: Some(op) };
                    return Outcome::handled();
                }
                Key::Char('g') => {
                    self.pending = Pending::G(Some(op));
                    return Outcome::handled();
                }
                _ => {}
            }
            self.pending = Pending::None;
            if let Some(motion) = self.motion_for_key(&key) {
                return self.operate_motion(op, motion, ctx);
            }
            self.reset_pending();
            return Outcome::handled();
        }

        if let Some(motion) = self.motion_for_key(&key) {
            return self.move_by(motion, ctx);
        }

        let Key::Char(ch) = key else {
            return match key {
                Key::Ctrl('w') => {
                    self.pending = Pending::Window;
                    Outcome::handled()
                }
                Key::Ctrl('g') => {
                    self.reset_pending();
                    Outcome { command: Some(Command::FileInfo), ..Outcome::handled() }
                }
                Key::Ctrl('r') => {
                    let n = self.take_count();
                    self.reset_pending();
                    Outcome { command: Some(Command::Redo(n)), ..Outcome::handled() }
                }
                // Visual block isn't supported; Ctrl-V selects whole lines.
                Key::Ctrl('v') => {
                    self.mode = Mode::VisualLine;
                    self.anchor = c;
                    Outcome::handled()
                }
                Key::Ctrl(k @ ('d' | 'u' | 'f' | 'b')) => self.page(k, ctx),
                _ => Outcome::handled(),
            };
        };

        if let Some(op) = Operator::from_char(ch) {
            self.pending = Pending::Operator(op);
            return Outcome::handled();
        }

        let n = self.take_count();
        let line_start = t::line_start(text, c);
        let line_end = t::line_end(text, c);
        let insert_at = |this: &mut Self, pos: usize| {
            this.mode = Mode::Insert;
            Outcome::at(pos)
        };
        match ch {
            'i' => insert_at(self, c),
            'a' => insert_at(self, if c < line_end { t::next(text, c) } else { c }),
            'I' => insert_at(self, t::first_non_blank(text, c)),
            'A' => insert_at(self, line_end),
            'o' | 'O' => {
                let indent: String =
                    text[line_start..line_end].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
                self.mode = Mode::Insert;
                if ch == 'o' {
                    let ins = format!("\n{indent}");
                    let cursor = line_end + ins.len();
                    Outcome { edit: Some((line_end..line_end, ins)), cursor: Some(cursor), ..Outcome::handled() }
                } else {
                    let ins = format!("{indent}\n");
                    let cursor = line_start + indent.len();
                    Outcome { edit: Some((line_start..line_start, ins)), cursor: Some(cursor), ..Outcome::handled() }
                }
            }
            'v' => {
                self.mode = Mode::Visual;
                self.anchor = c;
                Outcome::handled()
            }
            'V' => {
                self.mode = Mode::VisualLine;
                self.anchor = c;
                Outcome::handled()
            }
            'x' | 's' => {
                if c >= line_end {
                    return if ch == 's' { insert_at(self, c) } else { Outcome::handled() };
                }
                let mut e = c;
                for _ in 0..n {
                    if e < line_end {
                        e = t::next(text, e);
                    }
                }
                let op = if ch == 's' { Operator::Change } else { Operator::Delete };
                self.apply_operator(op, c..e, false, ctx)
            }
            'X' => {
                let mut s = c;
                for _ in 0..n {
                    if s > line_start {
                        s = t::prev(text, s);
                    }
                }
                if s == c {
                    return Outcome::handled();
                }
                self.apply_operator(Operator::Delete, s..c, false, ctx)
            }
            'D' | 'C' => {
                let op = if ch == 'D' { Operator::Delete } else { Operator::Change };
                let mut end = line_end;
                for _ in 1..n {
                    if end < text.len() {
                        end = t::line_end(text, end + 1);
                    }
                }
                self.apply_operator(op, c..end, false, ctx)
            }
            'S' => {
                let last = (t::line_of(text, c) + n - 1).min(t::line_count(text) - 1);
                let (span, _) = Self::op_span(text, c, t::line_start_of(text, last), Kind::Linewise);
                self.apply_operator(Operator::Change, span, true, ctx)
            }
            'Y' => {
                let last = (t::line_of(text, c) + n - 1).min(t::line_count(text) - 1);
                let (span, _) = Self::op_span(text, c, t::line_start_of(text, last), Kind::Linewise);
                self.apply_operator(Operator::Yank, span, true, ctx)
            }
            'r' => {
                self.count = Some(n);
                self.pending = Pending::Replace;
                Outcome::handled()
            }
            'f' | 'F' | 't' | 'T' => {
                self.count = Some(n);
                self.pending = Pending::Find { forward: ch.is_lowercase(), till: ch == 't' || ch == 'T', op: None };
                Outcome::handled()
            }
            'g' => {
                self.count = (n > 1).then_some(n);
                self.pending = Pending::G(None);
                Outcome::handled()
            }
            'p' | 'P' => self.paste(ch == 'p', n, ctx),
            'u' => Outcome { command: Some(Command::Undo(n)), ..Outcome::handled() },
            'J' => {
                let mut new = text.to_string();
                let mut cursor = c;
                for _ in 0..n.max(2) - 1 {
                    let e = t::line_end(&new, cursor);
                    if e >= new.len() {
                        break;
                    }
                    let next_start = e + 1;
                    let next_end = t::line_end(&new, next_start);
                    let rest = &new[next_start..next_end];
                    let nb = next_start + rest.len() - rest.trim_start().len();
                    let sep =
                        if nb == next_end || new[..e].ends_with(' ') || new[nb..].starts_with(')') { "" } else { " " };
                    new = splice(&new, &(e..nb), sep);
                    cursor = e;
                }
                if new == text {
                    return Outcome::handled();
                }
                let (range, with) = diff_edit(text, &new);
                Outcome { edit: Some((range, with)), cursor: Some(t::clamp_normal(&new, cursor)), ..Outcome::handled() }
            }
            '~' => {
                if c >= line_end {
                    return Outcome::handled();
                }
                let mut e = c;
                for _ in 0..n {
                    if e < line_end {
                        e = t::next(text, e);
                    }
                }
                let flipped: String = text[c..e]
                    .chars()
                    .flat_map(|ch| -> Vec<char> {
                        if ch.is_uppercase() { ch.to_lowercase().collect() } else { ch.to_uppercase().collect() }
                    })
                    .collect();
                let new = splice(text, &(c..e), &flipped);
                let cursor = t::clamp_normal(&new, c + flipped.len());
                Outcome { edit: Some((c..e, flipped)), cursor: Some(cursor), ..Outcome::handled() }
            }
            '*' | '#' => {
                let Some((s, e)) = t::word_under(text, c) else { return Outcome::handled() };
                let needle = format!("\\<{}\\>", &text[s..e]);
                self.last_search = Some((needle.clone(), ch == '*'));
                let Ok(re) = pattern::compile(&needle) else { return Outcome::handled() };
                match pattern::find(text, s, &re, ch == '*') {
                    Some(p) => Outcome::at(p),
                    None => Outcome::handled(),
                }
            }
            ':' | '/' | '?' => {
                self.command_line = Some(CommandLine::new(ch, ""));
                Outcome::handled()
            }
            _ => Outcome::handled(),
        }
    }

    fn move_by(&mut self, motion: Motion, ctx: &Ctx) -> Outcome {
        let raw = self.count;
        let n = self.take_count();
        match self.motion(motion, n, raw, ctx) {
            Some((p, _)) => {
                let p = if self.mode == Mode::Normal { t::clamp_normal(ctx.text, p) } else { p.min(ctx.text.len()) };
                Outcome::at(p)
            }
            None => Outcome::handled(),
        }
    }

    fn paste(&mut self, after: bool, n: usize, ctx: &Ctx) -> Outcome {
        let text = ctx.text;
        let c = ctx.cursor;
        let reg = self.register.clone();
        if reg.text.is_empty() {
            return Outcome::handled();
        }
        let body = reg.text.repeat(n.max(1));
        if reg.linewise {
            let (at, ins) = if after {
                let e = t::line_end(text, c);
                if e >= text.len() { (e, format!("\n{}", body.trim_end_matches('\n'))) } else { (e + 1, body.clone()) }
            } else {
                (t::line_start(text, c), body.clone())
            };
            let new = splice(text, &(at..at), &ins);
            let line_start = if ins.starts_with('\n') { at + 1 } else { at };
            let cursor = t::first_non_blank(&new, line_start);
            Outcome { edit: Some((at..at, ins)), cursor: Some(cursor), ..Outcome::handled() }
        } else {
            let at = if after && c < t::line_end(text, c) { t::next(text, c) } else { c };
            let new = splice(text, &(at..at), &body);
            let cursor = t::clamp_normal(&new, t::prev(&new, at + body.len()));
            Outcome { edit: Some((at..at, body)), cursor: Some(cursor), ..Outcome::handled() }
        }
    }

    // ---- Visual mode -----------------------------------------------------

    /// Ctrl-D / Ctrl-U (half a page) and Ctrl-F / Ctrl-B (a page, less two
    /// lines), in Normal and Visual mode.
    fn page(&mut self, k: char, ctx: &Ctx) -> Outcome {
        let (text, c) = (ctx.text, ctx.cursor);
        let n = self.take_count().max(1);
        let lines = match k {
            'd' | 'u' => (ctx.page_lines / 2).max(1),
            _ => ctx.page_lines.saturating_sub(2).max(1),
        } * n;
        let motion = if k == 'd' || k == 'f' { Motion::Down } else { Motion::Up };
        let last = t::line_count(text) - 1;
        let line = t::line_of(text, c);
        let steps = if matches!(motion, Motion::Down) { lines.min(last - line) } else { lines.min(line) };
        if steps == 0 {
            return Outcome::handled();
        }
        let (p, _) = self.motion(motion, steps, None, ctx).unwrap_or((c, Kind::Exclusive));
        Outcome::at(p)
    }

    fn handle_visual(&mut self, key: Key, ctx: &Ctx) -> Outcome {
        let text = ctx.text;
        let c = ctx.cursor;

        if let Pending::VisualTextObject { inner } = self.pending {
            self.pending = Pending::None;
            if let Key::Char(ch) = key
                && let Some((span, linewise)) = self.text_object(ch, inner, ctx)
                && span.end > span.start
            {
                self.anchor = span.start;
                if linewise {
                    self.mode = Mode::VisualLine;
                }
                let head = if linewise { t::prev(text, span.end) } else { t::prev(text, span.end) };
                return Outcome::at(head);
            }
            return Outcome::handled();
        }
        if let Pending::Find { forward, till, .. } = self.pending {
            self.pending = Pending::None;
            if let Key::Char(ch) = key {
                return self.move_by(Motion::Find { ch, forward, till }, ctx);
            }
            return Outcome::handled();
        }
        if let Pending::G(_) = self.pending {
            self.pending = Pending::None;
            return match key {
                Key::Char('g') => self.move_by(Motion::FileStart, ctx),
                _ => Outcome::handled(),
            };
        }

        if let Key::Char(d @ '0'..='9') = key {
            let digit = d.to_digit(10).unwrap() as usize;
            if digit != 0 || self.count.is_some() {
                self.count = Some(self.count.unwrap_or(0) * 10 + digit);
                return Outcome::handled();
            }
        }

        let exit = |this: &mut Self, cursor: usize| {
            this.mode = Mode::Normal;
            this.reset_pending();
            Outcome::at(t::clamp_normal(text, cursor))
        };

        if let Some(motion) = self.motion_for_key(&key) {
            return self.move_by(motion, ctx);
        }
        let Some((span, _)) = self.visual_selection(text, c) else { return Outcome::handled() };
        let linewise = self.mode == Mode::VisualLine;

        match key {
            Key::Esc => exit(self, c),
            Key::Char('v') if self.mode == Mode::Visual => exit(self, c),
            Key::Char('V') if self.mode == Mode::VisualLine => exit(self, c),
            Key::Char('v') => {
                self.mode = Mode::Visual;
                Outcome::handled()
            }
            Key::Char('V') => {
                self.mode = Mode::VisualLine;
                Outcome::handled()
            }
            Key::Char('o') => {
                let old = self.anchor;
                self.anchor = c;
                Outcome::at(old)
            }
            Key::Char(ch @ ('i' | 'a')) => {
                self.pending = Pending::VisualTextObject { inner: ch == 'i' };
                Outcome::handled()
            }
            Key::Char(ch @ ('f' | 'F' | 't' | 'T')) => {
                self.pending = Pending::Find { forward: ch.is_lowercase(), till: ch == 't' || ch == 'T', op: None };
                Outcome::handled()
            }
            Key::Char('g') => {
                self.pending = Pending::G(None);
                Outcome::handled()
            }
            Key::Char(ch @ ('d' | 'x' | 'c' | 's' | 'y' | '>' | '<')) => {
                let op = match ch {
                    'd' | 'x' => Operator::Delete,
                    'c' | 's' => Operator::Change,
                    'y' => Operator::Yank,
                    '>' => Operator::Indent,
                    _ => Operator::Outdent,
                };
                self.mode = Mode::Normal;
                self.reset_pending();
                let mut out = self.apply_operator(op, span.clone(), linewise, ctx);
                if op == Operator::Yank {
                    out.cursor = Some(if linewise { c.min(self.anchor) } else { span.start });
                }
                out
            }
            Key::Char('p' | 'P') => {
                let reg = self.register.clone();
                self.mode = Mode::Normal;
                self.reset_pending();
                let body = if linewise && !reg.linewise { format!("{}\n", reg.text) } else { reg.text.clone() };
                // The replaced text becomes the new register, as in Vim.
                self.register = Register { text: text[span.clone()].to_string(), linewise };
                let new = splice(text, &span, &body);
                let cursor = t::clamp_normal(&new, span.start);
                Outcome { edit: Some((span, body)), cursor: Some(cursor), ..Outcome::handled() }
            }
            Key::Char('J') => {
                self.mode = Mode::Normal;
                let lines = t::line_of(text, span.end.saturating_sub(1)) - t::line_of(text, span.start) + 1;
                self.count = Some(lines.max(2));
                self.handle_normal(Key::Char('J'), &Ctx { cursor: span.start, ..*ctx })
            }
            Key::Char('~') | Key::Char('u') | Key::Char('U') => {
                let s = &text[span.clone()];
                let changed: String = match key {
                    Key::Char('u') => s.to_lowercase(),
                    Key::Char('U') => s.to_uppercase(),
                    _ => s
                        .chars()
                        .flat_map(|ch| -> Vec<char> {
                            if ch.is_uppercase() { ch.to_lowercase().collect() } else { ch.to_uppercase().collect() }
                        })
                        .collect(),
                };
                self.mode = Mode::Normal;
                self.reset_pending();
                let new = splice(text, &span, &changed);
                let cursor = t::clamp_normal(&new, span.start);
                Outcome { edit: Some((span, changed)), cursor: Some(cursor), ..Outcome::handled() }
            }
            Key::Char(':') => {
                let (lo, hi) = (span.start, span.end.saturating_sub(1).max(span.start));
                self.last_visual = Some((t::line_of(text, lo), t::line_of(text, hi)));
                self.mode = Mode::Normal;
                self.reset_pending();
                self.command_line = Some(CommandLine::new(':', "'<,'>"));
                Outcome::at(t::clamp_normal(text, lo))
            }
            Key::Ctrl('v') => {
                self.mode = Mode::VisualLine;
                Outcome::handled()
            }
            // Paging extends the selection, as in Vim.
            Key::Ctrl(k @ ('d' | 'u' | 'f' | 'b')) => self.page(k, ctx),
            _ => Outcome::handled(),
        }
    }
}

#[cfg(test)]
mod tests;
