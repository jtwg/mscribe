//! Against a real Neovim (skipped where none is installed).

use super::*;

fn session() -> Option<Session> {
    if rpc::locate().is_none() {
        eprintln!("Neovim not found: skipping");
        return None;
    }
    Some(Session::start(80, 24).expect("Neovim starts"))
}

/// Type `keys` into a fresh buffer holding `text`; the text after.
fn run(s: &mut Session, text: &str, keys: &str) -> (String, State) {
    let buf = s.create_buffer(text, None).unwrap();
    s.prepare(buf, Some((0, 0)), Some(false)).unwrap();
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
        ("a\tb", "A\tc<Esc>", "a\tb\tc"),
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
    s.prepare(buf, None, Some(false)).unwrap();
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
    s.prepare(buf, None, Some(true)).unwrap();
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
fn text_and_offsets_convert() {
    assert_eq!(to_lines("a\nb\n"), (vec!["a".to_string(), "b".to_string()], true));
    assert_eq!(to_lines("a\nb"), (vec!["a".to_string(), "b".to_string()], false));
    assert_eq!(to_lines(""), (vec![String::new()], false));
    assert_eq!(from_lines(&["a", "b"], true), "a\nb\n");
    let text = "ab\ncafé\n";
    assert_eq!(offset_of(text, 1, 3), 6);
    assert_eq!(offset_of(text, 1, 4), 6, "inside é: back to its start");
    assert_eq!(offset_of(text, 1, 99), 8, "past the end: the line's end");
    assert_eq!(line_col_of(text, 6), (1, 3));
    assert_eq!(line_end(text, 0), 2);
}
