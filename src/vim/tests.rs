use super::*;

/// Plays the part of the editor: applies outcomes, keeps undo history, and
/// types characters the engine passes through in Insert mode.
struct Sim {
    vim: Vim,
    text: String,
    cursor: usize,
    history: history::History,
    commands: Vec<Command>,
    message: Option<String>,
}

impl Sim {
    /// `|` marks the cursor.
    fn new(marked: &str) -> Self {
        let cursor = marked.find('|').expect("mark the cursor with |");
        let text = marked.replacen('|', "", 1);
        Self { vim: Vim::default(), text, cursor, history: Default::default(), commands: vec![], message: None }
    }

    fn keys(&mut self, keys: &str) -> &mut Self {
        let mut chars = keys.chars().peekable();
        while let Some(c) = chars.next() {
            let key = if c == '<' && chars.peek().is_some_and(|n| *n != ' ' && *n != '>') {
                let name: String = chars.by_ref().take_while(|c| *c != '>').collect();
                match name.as_str() {
                    "esc" => Key::Esc,
                    "cr" => Key::Enter,
                    "bs" => Key::Backspace,
                    "up" => Key::Up,
                    "down" => Key::Down,
                    "left" => Key::Left,
                    "right" => Key::Right,
                    "s-left" => Key::WordLeft,
                    "s-right" => Key::WordRight,
                    "home" => Key::Home,
                    "end" => Key::End,
                    "del" => Key::Delete,
                    n if n.starts_with("c-") => Key::Ctrl(n.chars().nth(2).unwrap()),
                    "lt" => Key::Char('<'),
                    other => panic!("unknown key <{other}>"),
                }
            } else {
                Key::Char(c)
            };
            self.press(key);
        }
        self
    }

    fn press(&mut self, key: Key) {
        let ctx = Ctx { text: &self.text, cursor: self.cursor, page_lines: 10 };
        let was_mode = self.vim.mode;
        let out = self.vim.handle(key.clone(), &ctx);
        // The same change boundaries the app uses.
        if out.handled && history::starts_change(was_mode, self.vim.mode, out.edit.is_some()) {
            self.history.record(&self.text, self.cursor);
        }
        if !out.handled {
            // The editor types the key.
            assert_eq!(self.vim.mode, Mode::Insert, "only Insert mode passes keys through");
            match key {
                Key::Char(c) => {
                    self.text.insert(self.cursor, c);
                    self.cursor += c.len_utf8();
                }
                Key::Enter => {
                    self.text.insert(self.cursor, '\n');
                    self.cursor += 1;
                }
                Key::Backspace if self.cursor > 0 => {
                    let p = text::prev(&self.text, self.cursor);
                    self.text.replace_range(p..self.cursor, "");
                    self.cursor = p;
                }
                _ => {}
            }
            return;
        }
        if let Some((range, with)) = out.edit {
            self.text.replace_range(range, &with);
        }
        if let Some(c) = out.cursor {
            self.cursor = c;
        }
        match out.command {
            Some(Command::Undo(n)) => {
                if let Some(snap) = self.history.undo(&self.text, self.cursor, n) {
                    self.text = snap.text;
                    self.cursor = text::clamp_normal(&self.text, snap.cursor);
                }
            }
            Some(Command::Redo(n)) => {
                if let Some(snap) = self.history.redo(&self.text, self.cursor, n) {
                    self.text = snap.text;
                    self.cursor = text::clamp_normal(&self.text, snap.cursor);
                }
            }
            Some(cmd) => self.commands.push(cmd),
            None => {}
        }
        if out.message.is_some() {
            self.message = out.message;
        }
    }

    /// The text with `|` at the cursor.
    fn marked(&self) -> String {
        let mut s = self.text.clone();
        s.insert(self.cursor, '|');
        s
    }
}

#[track_caller]
fn check(start: &str, keys: &str, expect: &str) {
    let mut sim = Sim::new(start);
    sim.keys(keys);
    assert_eq!(sim.marked(), expect, "keys {keys:?} on {start:?}");
}

// ---- Motions ---------------------------------------------------------------

#[test]
fn hjkl_and_column_memory() {
    check("|abc\ndefgh\nij", "lljj", "abc\ndefgh\ni|j");
    check("abc\nde|fgh\nij", "jk", "abc\nde|fgh\nij");
    check("ab|c\nd\nefgh", "jj", "abc\nd\nef|gh");
    check("|abc", "h", "|abc");
    check("ab|c", "l", "ab|c");
}

#[test]
fn word_motions() {
    check("hel|lo world", "w", "hello |world");
    check("|foo.bar baz", "w", "foo|.bar baz");
    check("|foo.bar baz", "W", "foo.bar |baz");
    check("foo bar |baz", "b", "foo |bar baz");
    check("foo bar |baz", "2b", "|foo bar baz");
    check("|foo bar", "e", "fo|o bar");
    check("fo|o bar", "e", "foo ba|r");
    check("|a\n\nb", "w", "a\n|\nb");
}

#[test]
fn line_motions() {
    check("  ab|c", "0", "|  abc");
    check("  ab|c", "^", "  |abc");
    check("|abc\nxy", "$", "ab|c\nxy");
    check("|abc\nxy\nlonger", "$jj", "abc\nxy\nlonge|r");
}

#[test]
fn file_and_paragraph_motions() {
    check("a\nb\n|c", "gg", "|a\nb\nc");
    check("|a\nb\nc", "G", "a\nb\n|c");
    check("|a\nb\nc", "2G", "a\n|b\nc");
    check("|a\nb\n\nc", "}", "a\nb\n|\nc");
    check("a\n\nb\n|c", "{", "a\n|\nb\nc");
}

#[test]
fn find_and_repeat() {
    check("|a,b,c", "f,", "a|,b,c");
    check("|a,b,c", "f,;", "a,b|,c");
    check("|a,b,c", "f,;,", "a|,b,c");
    check("|a,b,c", "t,", "|a,b,c");
    check("a,b,|c", "F,", "a,b|,c");
    check("|a,b,c", "2f,", "a,b|,c");
}

#[test]
fn bracket_match() {
    check("|(a [b] c)", "%", "(a [b] c|)");
    check("(a [b] c|)", "%", "|(a [b] c)");
}

#[test]
fn search_and_star() {
    check("|alpha beta alpha", "/alpha<cr>", "alpha beta |alpha");
    check("|alpha beta alpha", "/alpha<cr>n", "|alpha beta alpha");
    check("|alpha beta alpha", "/alpha<cr>N", "|alpha beta alpha");
    check("|Alpha alpha", "/alpha<cr>", "Alpha |alpha");
    check("|alpha beta alpha", "*", "alpha beta |alpha");
    let mut sim = Sim::new("|abc");
    sim.keys("/zzz<cr>");
    assert_eq!(sim.message.as_deref(), Some("Pattern not found: zzz"));
}

#[test]
fn counts() {
    check("|a b c d e", "3w", "a b c |d e");
    check("|a\nb\nc\nd", "2j", "a\nb\n|c\nd");
}

// ---- Operators ---------------------------------------------------------------

#[test]
fn delete_with_motions() {
    check("|hello world", "dw", "|world");
    check("hello |world", "dw", "hello| ");
    check("|one two three", "2dw", "|three");
    check("|one two three", "d2w", "|three");
    check("ab|cd", "D", "a|b");
    check("ab|cd", "d$", "a|b");
    check("ab|cd", "d0", "|cd");
    check("|abc,d", "dt,", "|,d");
    check("|abc,d", "df,", "|d");
    check("|hello", "x", "|ello");
    check("|hello", "3x", "|lo");
    check("hel|lo", "X", "he|lo");
}

#[test]
fn delete_lines() {
    check("a\n|b\nc", "dd", "a\n|c");
    check("a\nb\n|c", "dd", "a\n|b");
    check("|a\nb\nc", "2dd", "|c");
    check("|a\nb\nc", "dj", "|c");
    check("a\n|b\nc", "dk", "|c");
    check("|only", "dd", "|");
    check("  a\n|b\n  c", "dd", "  a\n  |c");
}

#[test]
fn change() {
    check("|foo bar", "cwbaz<esc>", "ba|z bar");
    check("fo|o bar", "cwX<esc>", "fo|X bar");
    check("ab|cd", "Cxy<esc>", "abx|y");
    check("  |abc\nd", "ccx<esc>", "  |x\nd");
    check("|hello", "sj<esc>", "|jello");
    check("|abc", "Sx<esc>", "|x");
}

#[test]
fn yank_and_paste() {
    check("|a\nb\nc", "yyp", "a\n|a\nb\nc");
    check("|a\nb\nc", "yyP", "|a\na\nb\nc");
    check("a\nb\n|c", "yyp", "a\nb\nc\n|c");
    check("|ab cd", "ywP", "ab| ab cd");
    check("|abc", "xp", "b|ac");
    check("|a\nb", "ddp", "b\n|a");
    check("|abc", "yl3p", "aaa|abc");
}

#[test]
fn text_objects() {
    check("foo(b|ar, baz)", "di(", "foo(|)");
    check("foo(b|ar, baz)", "da(", "fo|o");
    check("say \"hi |there\" ok", "ci\"x<esc>", "say \"|x\" ok");
    check("say \"hi |there\" ok", "da\"", "say | ok");
    check("foo b|ar baz", "ciwX<esc>", "foo |X baz");
    check("foo |bar baz", "daw", "foo |baz");
    check("{a {b|} c}", "di{", "{a {|} c}");
    check("|a\nb\n\nc", "dap", "|c");
    check("|a\nb\n\nc", "dip", "|\nc");
}

#[test]
fn indent_and_case() {
    check("|x\ny", ">>", "  |x\ny");
    check("|x\ny", ">j", "  |x\n  y");
    check("    |x", "<lt><lt>", "  |x");
    check("|abc def", "~~~", "ABC| def");
    check("|abc", "rx", "|xbc");
    check("|abc", "2rx", "x|xc");
}

#[test]
fn join_lines() {
    check("|line one\nline two", "J", "line one| line two");
    check("|a\n   b\nc", "3J", "a b| c");
    check("|a\n\nb", "J", "|a\nb");
}

#[test]
fn insert_commands() {
    check("|hello", "A!<esc>", "hello|!");
    check("he|llo", "aX<esc>", "hel|Xlo");
    check("  he|llo", "IX<esc>", "  |Xhello");
    check("|a\nb", "ox<esc>", "a\n|x\nb");
    check("|a\nb", "Ox<esc>", "|x\na\nb");
    check("  |a", "ox<esc>", "  a\n  |x");
    check("|ab", "i<cr><esc>", "\n|ab");
}

#[test]
fn undo_redo() {
    check("|hello", "xxu", "|ello");
    check("|hello", "xxuu", "|hello");
    check("|hello", "xxuu<c-r>", "|ello");
}

// ---- Visual mode -------------------------------------------------------------

#[test]
fn visual_char() {
    check("|hello world", "ved", "| world");
    check("|hello world", "veyP", "hell|ohello world");
    check("hello |world", "vbd", "|orld");
    check("|abc", "vlU", "|ABc");
    check("ab|cd", "vhol<esc>", "abc|d");
}

#[test]
fn visual_line() {
    check("a\n|b\nc", "Vjd", "|a");
    check("a\n|b\nc", "Vd", "a\n|c");
    check("|a\nb", "Vy}p", "a\nb\n|a");
    check("|x\ny", "Vj>", "  |x\n  y");
}

#[test]
fn visual_text_objects() {
    check("foo(b|ar)", "vi(d", "foo(|)");
}

// ---- Command line ------------------------------------------------------------

#[test]
fn ex_commands() {
    let mut sim = Sim::new("|a\nb\nc");
    sim.keys(":w<cr>:wq<cr>:q!<cr>:x<cr>");
    assert_eq!(sim.commands, [Command::Save, Command::SaveQuit, Command::ForceQuit, Command::SaveQuit]);
    check("|a\nb\nc", ":3<cr>", "a\nb\n|c");
    check("|a\nb\nc", ":$<cr>", "a\nb\n|c");
    let mut sim = Sim::new("|a");
    sim.keys(":bogus<cr>");
    assert_eq!(sim.message.as_deref(), Some("Not an editor command: bogus"));
    check("|ab", ":w<bs><bs>x", "|b");
}

#[test]
fn escape_cancels_pending() {
    check("|abc", "d<esc>x", "|bc");
    check("|abc", "3<esc>x", "|bc");
}

#[test]
fn multibyte_text() {
    check("|é→ü", "x", "|→ü");
    check("|é→ü", "$", "é→|ü");
    check("é|→ü", "rA", "é|Aü");
}

#[test]
fn diff_edit_finds_minimal_change() {
    assert_eq!(diff_edit("abc", "abXc"), (2..2, "X".into()));
    assert_eq!(diff_edit("a\nb", "a b"), (1..2, " ".into()));
    assert_eq!(diff_edit("éé", "é"), (2..4, "".into()));
}

// ---- Search and replace ------------------------------------------------------

#[test]
fn substitute_whole_document() {
    check("|foo foo\nbar\nfoo", ":%s/foo/bar/g<cr>", "bar bar\nbar\n|bar");
    check("|foo foo\nfoo", ":%s/foo/bar/<cr>", "bar foo\n|bar");
    let mut sim = Sim::new("|foo foo\nfoo");
    sim.keys(":%s/foo/bar/g<cr>");
    assert_eq!(sim.message.as_deref(), Some("3 substitutions on 2 lines"));
    sim.keys("u");
    assert_eq!(sim.text, "foo foo\nfoo", "one undo reverts the whole :s");
}

#[test]
fn substitute_current_line_and_ranges() {
    check("a\n|a\na", ":s/a/b/<cr>", "a\n|b\na");
    check("|a\na\na\na", ":2,3s/a/b/<cr>", "a\nb\n|b\na");
    check("a\n|a\na\na", ":.,$s/a/b/<cr>", "a\nb\nb\n|b");
    check("|a\na\na", ":.,.+1s/a/b/<cr>", "b\n|b\na");
}

#[test]
fn substitute_visual_selection() {
    check("x\n|a1\na2\na3", "Vj:s/a/b/<cr>", "x\nb1\n|b2\na3");
    // Ctrl-V falls back to whole lines.
    check("|a1\na2\na3", "<c-v>j:s/a/b/<cr>", "b1\n|b2\na3");
    let mut sim = Sim::new("x\n|a1\na2");
    sim.keys("Vj:");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":'<,'>"));
}

#[test]
fn substitute_regex_and_errors() {
    check("|name: Ada\nname: Bob", ":%s/name: \\(\\w\\+\\)/[\\1]/<cr>", "[Ada]\n|[Bob]");
    check("|a, b, c", ":s/, /\\r/g<cr>", "a\nb\n|c");
    // Empty pattern reuses the last search.
    check("|cat dog cat", "/cat<cr>:s//cow/g<cr>", "|cow dog cow");
    let mut sim = Sim::new("|abc");
    sim.keys(":%s/zzz/y/<cr>");
    assert_eq!(sim.message.as_deref(), Some("Pattern not found: zzz"));
    assert_eq!(sim.text, "abc");
    sim.keys(":%s/a/b/c<cr>");
    assert!(sim.message.as_deref().unwrap().contains("isn't supported"));
    sim.keys(":%s/b/x/n<cr>");
    assert_eq!(sim.message.as_deref(), Some("1 match on 1 line"));
}

#[test]
fn regex_search() {
    check("|one two three", "/t\\w\\+e<cr>", "one two |three");
    check("|foo(1) foo", "/foo(<cr>", "|foo(1) foo");
    check("|a then the", "*", "|a then the");
    check("|the then the", "*", "the then |the");
}

#[test]
fn paging() {
    let text: String = (0..40).map(|i| format!("line {i}\n")).collect();
    let mut sim = Sim::new(&format!("|{text}"));
    sim.keys("<c-d>");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 5);
    sim.keys("<c-f>");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 13);
    sim.keys("<c-b><c-u>");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 0);
}

#[test]
fn ctrl_w_moves_between_sides() {
    let mut sim = Sim::new("|text");
    sim.keys("<c-w>l<c-w>h<c-w>w<c-w>v<c-w>x");
    assert_eq!(
        sim.commands,
        [
            Command::FocusSide(Side::Right),
            Command::FocusSide(Side::Left),
            Command::FocusSide(Side::Other),
            Command::SplitRight,
        ],
        "an unknown second key does nothing"
    );
    assert_eq!(sim.text, "text", "nothing typed or changed");
}

#[test]
fn ctrl_g_shows_file_info() {
    let mut sim = Sim::new("a\nb\n|c\nd");
    sim.keys("<c-g>");
    assert_eq!(sim.commands, [Command::FileInfo]);
    assert_eq!(file_info(Some("notes.md"), true, 3, 1, 4), "\"notes.md\" [Modified] line 3 of 4 --75%-- col 1");
    assert_eq!(file_info(None, false, 1, 5, 1), "[No Name] line 1 of 1 --100%-- col 5");
}

/// Paging in Visual mode moves the cursor and extends the selection.
#[test]
fn paging_in_visual_mode() {
    let text: String = (0..40).map(|i| format!("line {i}\n")).collect();
    let mut sim = Sim::new(&format!("|{text}"));
    sim.keys("V<c-f>");
    assert_eq!(sim.vim.mode, Mode::VisualLine, "still selecting");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 8);
    let (range, _) = sim.vim.visual_selection(&sim.text, sim.cursor).unwrap();
    assert_eq!(text::line_of(&sim.text, range.end.saturating_sub(1)), 8, "the selection reaches line 8");
    sim.keys("<c-d>");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 13);
    sim.keys("<c-b>");
    assert_eq!(text::line_of(&sim.text, sim.cursor), 5);
    // And the whole paged selection can be deleted.
    let mut sim = Sim::new(&format!("|{text}"));
    sim.keys("v<c-d>d");
    assert_eq!(sim.vim.mode, Mode::Normal);
    assert!(sim.text.starts_with("ine 5"), "deleted from the start to the cursor: {:?}", &sim.text[..12]);
}

#[test]
fn change_with_counts() {
    check("|a b c d e f g h i j", "c8wX<esc>", "|X i j");
    check("|a b c d", "2c2wX<esc>", "|X");
}

// ---- Command-line history ----------------------------------------------------

#[test]
fn ex_history_up_and_down() {
    let mut sim = Sim::new("|a b c");
    sim.keys(":s/a/x/<cr>:s/b/y/<cr>");
    assert_eq!(sim.vim.ex_history, ["s/a/x/", "s/b/y/"]);
    sim.keys(":<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":s/b/y/"));
    sim.keys("<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":s/a/x/"));
    sim.keys("<up>"); // already at the oldest
    assert_eq!(sim.vim.command_line().as_deref(), Some(":s/a/x/"));
    sim.keys("<down>");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":s/b/y/"));
    sim.keys("<down>"); // past the newest: back to what was typed
    assert_eq!(sim.vim.command_line().as_deref(), Some(":"));
    sim.keys("<esc>");
}

#[test]
fn ex_history_filters_by_typed_prefix() {
    let mut sim = Sim::new("|a\nb\nc");
    sim.keys(":%s/a/b/<cr>:2<cr>:%s/c/d/<cr>:3<cr>");
    sim.keys(":%<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":%s/c/d/"));
    sim.keys("<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some(":%s/a/b/"));
}

#[test]
fn history_is_recalled_and_rerun() {
    // Run a substitution, then repeat it on another line from history.
    check("|a\na", ":s/a/z/<cr>j:<up><cr>", "z\n|z");
    // Reusing an entry moves it to the newest position, with no duplicate.
    let mut sim = Sim::new("|x");
    sim.keys(":1<cr>:2<cr>:<up><up><cr>");
    assert_eq!(sim.vim.ex_history, ["2", "1"]);
}

#[test]
fn search_history_is_separate() {
    let mut sim = Sim::new("|foo bar foo");
    sim.keys("/bar<cr>:1<cr>/<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some("/bar"));
    sim.keys("<esc>?<up>");
    assert_eq!(sim.vim.command_line().as_deref(), Some("?bar"));
}

#[test]
fn arrows_move_in_normal_mode_and_are_swallowed_by_the_command_line() {
    check("|ab\ncd", "<right><down>", "ab\nc|d");
    check("|ab", ":<left><right><esc>x", "|b");
}

// ---- Command-line editing ----------------------------------------------------

fn command_line_after(keys: &str) -> (String, String) {
    let mut sim = Sim::new("|abc");
    sim.keys(keys);
    sim.vim.command_line_parts().expect("command line open")
}

#[test]
fn command_line_cursor_moves_and_inserts() {
    assert_eq!(command_line_after(":%s/foo/bar/g<left><left><left>X"), (":%s/foo/baX".into(), "r/g".into()));
    assert_eq!(command_line_after(":abc<home>X"), (":X".into(), "abc".into()));
    assert_eq!(command_line_after(":abc<home><end>X"), (":abcX".into(), "".into()));
    assert_eq!(command_line_after(":abc<c-b>X<c-e>Y"), (":XabcY".into(), "".into()));
    assert_eq!(command_line_after(":abc<left><left><right>"), (":ab".into(), "c".into()));
    // Left stops at the start; Right stops at the end.
    assert_eq!(command_line_after(":a<left><left><left>"), (":".into(), "a".into()));
    assert_eq!(command_line_after(":a<right><right>"), (":a".into(), "".into()));
}

#[test]
fn command_line_deletes() {
    assert_eq!(command_line_after(":abcd<left><left><bs>"), (":a".into(), "cd".into()));
    assert_eq!(command_line_after(":abcd<left><left><del>"), (":ab".into(), "d".into()));
    assert_eq!(command_line_after(":%s/foo/bar<c-w>"), (":%s/foo/".into(), "".into()));
    assert_eq!(command_line_after(":one two<left><left><c-u>"), (":".into(), "wo".into()));
}

#[test]
fn command_line_words() {
    // Punctuation is its own stop, which makes hopping between the parts of
    // `:s/pattern/replacement/` easy.
    assert_eq!(command_line_after(":%s/foo bar/x<s-left>"), (":%s/foo bar/".into(), "x".into()));
    assert_eq!(command_line_after(":%s/foo bar/x<s-left><s-left>"), (":%s/foo bar".into(), "/x".into()));
    assert_eq!(command_line_after(":%s/foo bar/x<s-left><s-left><s-left>"), (":%s/foo ".into(), "bar/x".into()));
    assert_eq!(command_line_after(":one two<home><s-right>"), (":one".into(), " two".into()));
}

#[test]
fn edit_a_recalled_command_and_run_it() {
    // Recall `:s/a/x/`, move left into it, change x to y, and run it.
    check("|a\na", ":s/a/x/<cr>j:<up><left><bs>y<cr>", "x\n|y");
}

#[test]
fn multibyte_command_line() {
    assert_eq!(command_line_after(":é→ü<left><bs>"), (":é".into(), "ü".into()));
}

// ---- Undo as whole changes ---------------------------------------------------

#[test]
fn undo_whole_changes() {
    // A change command and its typing undo together.
    check("|foo bar", "cwbaz<esc>u", "|foo bar");
    check("|ab", "ihello world<esc>u", "|ab");
    check("|a", "onew line<esc>u", "|a");
    check("|a b", "Afoo<esc>u", "a |b");
    // Redo brings the whole change back.
    check("|foo bar", "cwbaz<esc>u<c-r>", "|baz bar");
}

#[test]
fn undo_counts() {
    check("|abcd", "xxx3u", "|abcd");
    check("|abcd", "xxx3u2<c-r>", "|cd");
    check("|abcd", "xu9u", "|abcd");
}

#[test]
fn empty_inserts_are_not_undo_steps() {
    check("|abc", "xi<esc>u", "|abc");
}

#[test]
fn new_change_after_undo_clears_redo() {
    check("|abc", "xux<c-r>", "|bc");
}
