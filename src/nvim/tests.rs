//! Against a real Neovim (skipped where none is installed).

use super::*;

fn session() -> Option<Session> {
    if rpc::locate().is_none() {
        eprintln!("Neovim not found: skipping");
        return None;
    }
    Some(Session::start(80, 24, Arc::new(|| None)).expect("Neovim starts"))
}

/// A session with a clipboard of its own, for the tests to set.
fn session_with_clipboard() -> Option<(Session, Arc<Mutex<Option<String>>>)> {
    rpc::locate()?;
    let clip: Arc<Mutex<Option<String>>> = Default::default();
    let read = clip.clone();
    let s = Session::start(80, 24, Arc::new(move || read.lock().unwrap().clone())).expect("Neovim starts");
    Some((s, clip))
}

fn set(clip: &Mutex<Option<String>>, text: &str) {
    *clip.lock().unwrap() = Some(text.to_string());
}

/// A terminal opened other than by `:terminal` (which says there's none)
/// has its program stopped at once; a document's buffer that became one is
/// reported lost, its text untouched, and another made in its place.
#[test]
fn no_terminal() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("mscribe-noterm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ran = dir.join("ran");
    let buf = s.create_buffer("doc", None).unwrap();
    s.prepare(buf, None, Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    let cmd = format!(":call jobstart(['sh', '-c', 'sleep 1; touch {}'], {{'term': v:true}})<CR>", ran.display());
    let state = s.input(buf, &cmd, &mut tick).unwrap();
    assert!(state.lost, "the document's buffer is a terminal now: {:?}", s.screen.message);
    assert_eq!(state.change, None, "and its text isn't taken");
    let mut got = s.take_requests();
    for _ in 0..20 {
        if !got.is_empty() {
            break;
        }
        let _ = s.input(buf, "", &mut tick);
        got = s.take_requests();
    }
    assert_eq!(got, vec![(buf, Request::NoTerminal)]);
    s.delete_buffer(buf);
    // A new buffer for the document works as before.
    let buf = s.create_buffer("doc", None).unwrap();
    s.prepare(buf, None, Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    s.input(buf, "x", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "oc");
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert!(!ran.exists(), "the program was stopped");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `gx`, `:Open` and anything else calling `vim.ui.open` ask mscribe to
/// open the link (by its rules for links); Neovim opens nothing itself.
#[test]
fn gx_asks_mscribe_to_open_links() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("mscribe-gx-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ran = dir.join("ran");
    let script = dir.join("setup.command");
    std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let text = format!("[setup]({})\nhttps://example.com/x", script.display());
    let buf = s.create_buffer(&text, None).unwrap();
    s.prepare(buf, Some((0, 10)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    let ask = |s: &mut Session, keys: &str, tick: &mut u64| {
        s.input(buf, keys, tick).unwrap();
        let mut got = s.take_requests();
        for _ in 0..20 {
            if !got.is_empty() {
                break;
            }
            s.input(buf, "", tick).unwrap();
            got = s.take_requests();
        }
        got
    };
    let path = script.display().to_string();
    assert_eq!(ask(&mut s, "gx", &mut tick), vec![(buf, Request::OpenLink(path))]);
    assert_eq!(
        ask(&mut s, "jgx", &mut tick),
        vec![(buf, Request::OpenLink("https://example.com/x".into()))]
    );
    assert_eq!(
        ask(&mut s, "0vegx<Esc>", &mut tick),
        vec![(buf, Request::OpenLink("https".into()))],
        "Visual gx: the selection"
    );
    assert_eq!(
        ask(&mut s, ":Open file:///System/Applications/Calculator.app<CR>", &mut tick),
        vec![(buf, Request::OpenLink("file:///System/Applications/Calculator.app".into()))]
    );
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert!(!ran.exists(), "Neovim ran nothing");
    s.delete_buffer(buf);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Neovim finds runtime files in its own runtime only.
#[test]
fn only_its_own_runtime() {
    let Some(mut s) = session() else { return };
    let paths = s.rpc.call("nvim_eval", vec!["[&runtimepath, &packpath, $VIMRUNTIME]".into()]).unwrap();
    let paths: Vec<&str> = paths.as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(paths[0], paths[2], "runtimepath");
    assert_eq!(paths[1], paths[2], "packpath");
}

/// Neovim's server socket is closed: no other program can reach it.
#[test]
fn no_server_socket() {
    let Some(mut s) = session() else { return };
    assert_eq!(s.rpc.call("nvim_eval", vec!["len(serverlist())".into()]).unwrap(), Value::from(0));
}

/// Type `keys` into a fresh buffer holding `text`; the text after.
fn run(s: &mut Session, text: &str, keys: &str) -> (String, State) {
    let buf = s.create_buffer(text, None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    let state = s.input(buf, keys, &mut tick).unwrap();
    let after = s.text(buf).unwrap();
    s.delete_buffer(buf);
    (after, state)
}

#[test]
fn vim_commands_work() {
    let Some(mut s) = session() else { return };
    let cases = [
        ("one two three", "ciwX<Esc>w.w.", "X X X"),
        ("keep this foo bar", "wc/foo<CR>new <Esc>", "keep new foo bar"),
        ("a\nb\nc", "<C-v>jjI- <Esc>", "- a\n- b\n- c"),
        ("ab\nabcd\na", "<C-v>jj$A;<Esc>", "ab;\nabcd;\na;"),
        ("1\n2\n3", "qaA.<Esc>jq2@a", "1.\n2.\n3."),
        ("x 41", "<C-a>", "x 42"),
        ("a\tb", "A<C-v><Tab>c<Esc>", "a\tb\tc"),
        ("a\tb", "A<Tab>c<Esc>", "a\tb c"),
        ("x", "I<Tab><Esc>>>", "    x"),
        ("café ünïcode", "wcwXY<Esc>", "café XY"),
        ("ends with newline\n", "ddix<Esc>", "x\n"),
        ("<tag>", "f<lt>x", "tag>"),
    ];
    for (text, keys, want) in cases {
        let (got, _) = run(&mut s, text, keys);
        assert_eq!(got, want, "{keys:?} on {text:?}");
    }
}

#[test]
fn state_reports_mode_cursor_and_selection() {
    let Some(mut s) = session() else { return };
    let (_, st) = run(&mut s, "hello world", "w");
    assert_eq!((st.mode, st.cursor), (Mode::Normal, (0, 6)));
    let (_, st) = run(&mut s, "hello world", "i");
    assert_eq!(st.mode, Mode::Insert);
    let (_, st) = run(&mut s, "ab\ncd\nef", "l<C-v>j");
    assert_eq!(st.mode, Mode::VisualBlock);
    assert_eq!(st.visual, vec![(0, 1, Some(2)), (1, 1, Some(2))]);
    let (_, st) = run(&mut s, "ab\ncd", "Vj");
    assert_eq!(st.mode, Mode::VisualLine);
    assert_eq!(st.visual.len(), 2);
    // An operator waits for its motion.
    let (_, st) = run(&mut s, "ab", "d");
    assert!(st.blocking, "{st:?} {:?}", s.screen);
    assert_eq!(s.screen.showcmd, "d");
    let _ = run(&mut s, "", "<Esc>");
}

#[test]
fn the_command_line_and_messages_are_reported() {
    let Some(mut s) = session() else { return };
    let mut tick = 0;
    let buf = s.create_buffer("text", None).unwrap();
    s.prepare(buf, None, Some(false), None).unwrap();
    let st = s.input(buf, ":s/te", &mut tick).unwrap();
    assert_eq!(st.mode, Mode::CommandLine);
    assert_eq!(s.screen.cmdline, Some((":".into(), "s/te".into(), 4)));
    s.input(buf, "<Esc>", &mut tick).unwrap();
    assert_eq!(s.screen.cmdline, None);
    s.input(buf, ":nosuchcommand<CR>", &mut tick).unwrap();
    assert!(s.screen.message.as_deref().is_some_and(|m| m.contains("E492")), "{:?}", s.screen.message);
    s.input(buf, "qa", &mut tick).unwrap();
    assert_eq!(s.screen.recording.as_deref(), Some("recording @a"));
    s.input(buf, "q", &mut tick).unwrap();
    assert_eq!(s.screen.recording, None);
}

/// Security: Neovim never writes, quits or opens files itself; mscribe is
/// asked instead.
#[test]
fn writing_quitting_and_splitting_go_to_mscribe() {
    let Some(mut s) = session() else { return };
    let dir = std::env::temp_dir().join(format!("mscribe-nvim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("notes.md");
    std::fs::write(&file, "on disk").unwrap();
    let buf = s.create_buffer("edited", Some(&file)).unwrap();
    s.prepare(buf, None, Some(true), None).unwrap();
    let mut tick = s.tick(buf);
    let cases = [
        (":w<CR>", Request::Save),
        (":w!<CR>", Request::Save),
        (":update<CR>", Request::Save),
        (":q<CR>", Request::Quit),
        (":q!<CR>", Request::ForceQuit),
        (":wq<CR>", Request::SaveQuit),
        (":x<CR>", Request::SaveQuit),
        (":qa!<CR>", Request::ForceQuit),
        ("ZZ", Request::SaveQuit),
        ("ZQ", Request::ForceQuit),
        ("<C-w>v", Request::SplitRight),
        (":vsplit<CR>", Request::SplitRight),
        ("<C-w>s", Request::SplitBelow),
        (":split<CR>", Request::SplitBelow),
        (":new<CR>", Request::SplitBelow),
        ("<C-w>h", Request::FocusLeft),
        ("<C-w>w", Request::FocusOther),
        (":terminal<CR>", Request::NoTerminal),
        (":ter zsh<CR>", Request::NoTerminal),
        (":vert ter<CR>", Request::NoTerminal),
        (":tab terminal!<CR>", Request::NoTerminal),
    ];
    for (keys, want) in cases {
        s.input(buf, keys, &mut tick).unwrap();
        // rpcnotify from a scheduled callback arrives a moment later.
        let mut got = s.take_requests();
        for _ in 0..20 {
            if !got.is_empty() {
                break;
            }
            s.input(buf, "", &mut tick).unwrap();
            got = s.take_requests();
        }
        assert_eq!(got, vec![(buf, want)], "{keys}");
    }
    // Writing elsewhere is refused, and nothing is written.
    let other = dir.join("other.md");
    s.input(buf, &format!(":w {}<CR>", other.display()), &mut tick).unwrap();
    assert!(!other.exists(), "no file written");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "on disk", "the file isn't touched");
    // Opening another file doesn't replace the document's buffer.
    s.input(buf, &format!(":e {}<CR>", other.display()), &mut tick).unwrap();
    s.input(buf, "<Esc>", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "edited");
    assert!(s.alive(), "Neovim is still running");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_and_lines_convert() {
    assert_eq!(to_lines("a\nb\n"), (vec!["a".to_string(), "b".to_string()], true));
    assert_eq!(to_lines("a\nb"), (vec!["a".to_string(), "b".to_string()], false));
    assert_eq!(to_lines(""), (vec![String::new()], false));
    assert_eq!(from_lines(&["a", "b"], true), "a\nb\n");
}

/// Neovim's window is the editor's view: `H`, `L`, Ctrl-E, `zz` and
/// Ctrl-D count from it, and a cursor out of view moves into it.
#[test]
fn the_view_follows_the_editor() {
    let Some(mut s) = session() else { return };
    let text: String = (1..=100).map(|n| format!("line {n}\n")).collect();
    let buf = s.create_buffer(&text, None).unwrap();
    let mut tick = s.tick(buf);
    // Lines 10-14 (from 0) shown; the cursor, at the top of the file, moves into view.
    s.prepare(buf, Some((0, 0)), Some(false), Some((10, 5))).unwrap();
    let state = s.input(buf, "<Esc>", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (10, 10));
    let state = s.input(buf, "L", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (10, 14), "L: the bottom line");
    let state = s.input(buf, "<C-e>", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (11, 14), "Ctrl-E scrolls a line");
    let state = s.input(buf, "50Gzz", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (47, 49), "zz centres line 50");
    let state = s.input(buf, "zt", &mut tick).unwrap();
    assert_eq!(state.top, 49);
    let state = s.input(buf, "<C-d>", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (51, 51), "Ctrl-D: half of 5 lines");
    // A taller view, scrolled elsewhere by the editor.
    s.prepare(buf, None, None, Some((80, 20))).unwrap();
    let state = s.input(buf, "M", &mut tick).unwrap();
    assert_eq!((state.top, state.cursor.0), (80, 89), "M: the middle of 20 lines");
    s.delete_buffer(buf);
}

/// The `+` and `*` registers, and plain yanks, deletes and puts, are the
/// clipboard mscribe gives Neovim; what's copied comes back to mscribe.
#[test]
fn the_plus_and_star_registers_are_the_clipboard() {
    let Some((mut s, clip)) = session_with_clipboard() else { return };
    s.use_clipboard(true).unwrap();
    let buf = s.create_buffer("one two\nthree", None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    s.input(buf, "\"+yiw", &mut tick).unwrap();
    assert_eq!(s.take_copied().as_deref(), Some("one"));
    s.input(buf, "j\"*yy", &mut tick).unwrap();
    assert_eq!(s.take_copied().as_deref(), Some("three\n"), "a line, with its line break");
    // Plain yanks and deletes too.
    s.input(buf, "gg$yb", &mut tick).unwrap();
    assert_eq!(s.take_copied().as_deref(), Some("tw"));
    // `yb` left the cursor on the "t".
    s.input(buf, "x", &mut tick).unwrap();
    assert_eq!(s.take_copied().as_deref(), Some("t"));
    s.input(buf, "u", &mut tick).unwrap();
    // Text ending in a line break pastes as lines, other text where the cursor is.
    set(&clip, "pasted\n");
    s.input(buf, "gg\"+p", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "one two\npasted\nthree");
    set(&clip, "X");
    s.input(buf, "gg\"*P", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "Xone two\npasted\nthree");
    set(&clip, "a\r\nb\r\n");
    s.input(buf, "G\"+p", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "Xone two\npasted\nthree\na\nb");
    s.delete_buffer(buf);
}

/// A yank and a put in the same keys (a macro, `.`): the put has what was
/// yanked, before mscribe has put it on the clipboard. Nothing reads the
/// clipboard but a paste.
#[test]
fn a_yank_then_put_in_one_go() {
    let Some((mut s, clip)) = session_with_clipboard() else { return };
    s.use_clipboard(true).unwrap();
    set(&clip, "elsewhere");
    let buf = s.create_buffer("one", None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    s.input(buf, "yiwP", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "oneone");
    assert_eq!(s.take_copied().as_deref(), Some("one"));
    // On the clipboard now (mscribe put it there): the next put reads it.
    set(&clip, "two");
    s.input(buf, "$p", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "oneonetwo");
    s.delete_buffer(buf);
}

/// The clipboard may take a while to read (macOS asking the user whether
/// mscribe may): Neovim waits for it; mscribe doesn't, and finds what
/// happened once it's done.
#[test]
fn a_slow_clipboard_doesnt_hold_mscribe_up() {
    let Some(_) = session() else { return };
    let read: ReadClipboard = Arc::new(|| {
        std::thread::sleep(std::time::Duration::from_millis(1200));
        Some("slow".to_string())
    });
    let mut s = Session::start(80, 24, read).unwrap();
    s.use_clipboard(true).unwrap();
    let buf = s.create_buffer("one", None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    let started = std::time::Instant::now();
    assert_eq!(s.input(buf, "$p", &mut tick).unwrap_err(), rpc::WAITING);
    assert!(started.elapsed() < std::time::Duration::from_millis(300), "not held up");
    assert!(s.waiting_on_us());
    while s.waiting_on_us() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let state = s.input(buf, "", &mut tick).unwrap();
    assert!(state.change.is_some());
    assert_eq!(s.text(buf).unwrap(), "oneslow");
    s.delete_buffer(buf);
}

/// Plain `p` pastes what's on the clipboard, even after a yank in Vim;
/// with the setting off, plain yanks stay in Neovim.
#[test]
fn plain_put_pastes_the_clipboard() {
    let Some((mut s, clip)) = session_with_clipboard() else { return };
    s.use_clipboard(true).unwrap();
    let buf = s.create_buffer("one", None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    s.input(buf, "yiw", &mut tick).unwrap();
    s.take_copied();
    // Something else copied in another app.
    set(&clip, "two");
    s.input(buf, "$p", &mut tick).unwrap();
    assert_eq!(s.text(buf).unwrap(), "onetwo");
    s.use_clipboard(false).unwrap();
    s.input(buf, "0yiw", &mut tick).unwrap();
    assert_eq!(s.take_copied(), None);
    s.input(buf, "\"+yiw", &mut tick).unwrap();
    assert_eq!(s.take_copied().as_deref(), Some("onetwo"), "\"+ still does");
    s.delete_buffer(buf);
}

/// How long a key that changes a large document takes (run by hand:
/// `cargo test large_document_timing -- --ignored --nocapture`).
#[test]
#[ignore]
fn large_document_timing() {
    let Some(mut s) = session() else { return };
    for lines in [1_000usize, 10_000, 50_000] {
        let text: String = (0..lines).map(|n| format!("Line {n} of a long document, with some words in it.\n")).collect();
        let buf = s.create_buffer(&text, None).unwrap();
        s.prepare(buf, Some((lines / 2, 0)), Some(false), None).unwrap();
        let mut tick = s.tick(buf);
        let t = Instant::now();
        let n = 20;
        for _ in 0..n {
            let state = s.input(buf, "x", &mut tick).unwrap();
            assert!(state.change.is_some());
        }
        let per_key = t.elapsed() / n;
        let t = Instant::now();
        let moved = s.input(buf, "j", &mut tick).unwrap();
        assert!(moved.change.is_none());
        eprintln!("{lines} lines ({} KB): edit {per_key:?}, move {:?}", text.len() / 1024, t.elapsed());
        s.delete_buffer(buf);
    }
}

/// `text` with `change` applied, as the editor applies it.
fn apply(text: &str, change: &Change) -> String {
    match change {
        Change::Text(new) => new.clone(),
        Change::Lines { edits, eol } => {
            let mut text = text.to_string();
            for edit in edits {
                // As the editor counts: "a\n" is one line ending in a line
                // break, or two (the second empty) if the text doesn't end in one.
                let lines = text.matches('\n').count() + 1 - usize::from(*eol);
                let starts: Vec<usize> = std::iter::once(0)
                    .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                    .collect();
                let (range, with) = edit_range(edit, text.len(), lines, *eol, |k| starts[k]);
                text.replace_range(range, &with);
            }
            text
        }
    }
}

/// Line by line, the changes Neovim reports rebuild its text exactly:
/// every kind of edit, at the start, middle and end, with and without a
/// final line break.
#[test]
fn line_changes_rebuild_the_text() {
    let Some(mut s) = session() else { return };
    let texts = ["one\ntwo\nthree\n", "one\ntwo\nthree", "", "\n", "solo", "a\n\nb\n\n"];
    let keys = [
        "x", "dd", "Gdd", "ggdG", "Go4<Esc>", "ggOzero<Esc>", "yyGp", "yyggP", "Jx", "GJ", "ix<CR>y<Esc>",
        "A<CR><CR><Esc>", "G$a<CR>end<Esc>", ":%s/o/0/g<CR>", ":g/t/d<CR>", "ddu", "ddu<C-r>", "Gddu",
        "ggVGd", "ggVGyP", "<C-v>GI- <Esc>", "ggcGnew<Esc>", ">>", "Gx", "GA!<Esc>", ":$d<CR>", ":1d<CR>",
        "3ix<Esc>", "qaA.<Esc>jq9@a", "GddGdd", "ggJJJJ",
    ];
    for text in texts {
        for key in keys {
            let buf = s.create_buffer(text, None).unwrap();
            s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
            let mut tick = s.tick(buf);
            let mut mine = text.to_string();
            let state = s.input(buf, key, &mut tick).unwrap();
            if let Some(change) = &state.change {
                mine = apply(&mine, change);
            }
            let theirs = s.text(buf).unwrap();
            assert_eq!(mine, theirs, "{text:?} after {key:?}");
            s.delete_buffer(buf);
        }
    }
}

/// The `:` and `/` history mscribe saves and restores: what an earlier
/// launch saved comes first, then what's typed, newest last, cut to the
/// newest few.
#[test]
fn history_is_saved_and_restored() {
    let Some(mut s) = session() else { return };
    s.add_history(&["s/a/b/".into(), "set nu".into()], &["old".into()]).unwrap();
    let buf = s.create_buffer("one\ntwo", None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false), None).unwrap();
    let mut tick = s.tick(buf);
    s.input(buf, ":s/one/1/<CR>", &mut tick).unwrap();
    s.input(buf, "/two<CR>", &mut tick).unwrap();
    let (ex, search) = s.history_lists(200).unwrap();
    assert_eq!(ex, ["s/a/b/", "set nu", "s/one/1/"]);
    assert_eq!(search, ["old", "one", "two"], ":s's pattern is a search too, as in Vim");
    let (ex, _) = s.history_lists(2).unwrap();
    assert_eq!(ex, ["set nu", "s/one/1/"], "the newest two");
    s.forget_history();
    assert_eq!(s.history_lists(200).unwrap(), (vec![], vec![]));
    s.delete_buffer(buf);
}
