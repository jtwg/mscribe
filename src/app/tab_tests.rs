//! Documents, tabs and side-by-side groups, in headless test windows with a
//! real MainWindow (settings, themes and history go to a temporary folder
//! under test).

use gpui_kit::{Entity, Focusable as _, TestAppContext, VisualTestContext};

use super::MainWindow;
use super::doc::DocView;
use super::tabs::SplitRight;
use crate::settings::Layout;
use crate::vim::Command;

fn window(cx: &mut TestAppContext) -> (Entity<MainWindow>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| MainWindow::new(None, false, window, cx));
    (view, cx)
}

/// The document in front.
fn front(view: &Entity<MainWindow>, cx: &mut VisualTestContext) -> Entity<DocView> {
    view.read_with(cx, |this, _| this.doc().clone())
}

/// Give the document in front some unsaved text.
fn type_unsaved(view: &Entity<MainWindow>, text: &str, cx: &mut VisualTestContext) {
    let doc = front(view, cx);
    let text = text.to_string();
    doc.update_in(cx, |d, window, cx| {
        d.editor.update(cx, |e, cx| e.set_value(text, window, cx));
        d.update_dirty(window, cx);
    });
}

/// A folder of its own for each test's files.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mscribe-tab-tests-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn tab_counts(view: &Entity<MainWindow>, cx: &mut VisualTestContext) -> Vec<usize> {
    view.read_with(cx, |this, _| this.groups.iter().map(|g| g.tabs.len()).collect())
}

/// Security review #1: Vim's :q in a clean tab closes that tab only; the
/// other tab's unsaved changes stay.
#[gpui_kit::test]
fn vim_quit_closes_only_its_tab(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    type_unsaved(&view, "unsaved work", cx);
    let kept = front(&view, cx);
    for command in [Command::Quit, Command::ForceQuit] {
        view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
        assert_eq!(tab_counts(&view, cx), vec![2]);
        let doc = front(&view, cx);
        doc.update_in(cx, |d, window, cx| d.run_vim_command(command.clone(), window, cx));
        cx.run_until_parked();
        assert_eq!(tab_counts(&view, cx), vec![1], "{command:?} closed just its tab");
        assert_eq!(front(&view, cx), kept);
        kept.read_with(cx, |d, cx| {
            assert!(d.dirty, "the other tab's changes are still there");
            assert_eq!(d.editor.read(cx).value().as_ref(), "unsaved work");
        });
    }
}

/// Security review #3: turning history off forgets the `:` and `/`
/// history (Neovim's, shared by every document).
#[gpui_kit::test]
fn history_off_forgets_the_history(cx: &mut TestAppContext) {
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    type_unsaved(&view, "secret text", cx);
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.vim_input(":s/secret/x/<CR>", window, cx);
        d.vim_input("/password<CR>", window, cx);
    });
    let history = |cx: &mut VisualTestContext| doc.update(cx, |d, cx| d.vim_history_for_tests(cx));
    assert!(history(cx).contains(&"s/secret/x/".to_string()));
    view.update_in(cx, |this, window, cx| this.set_remember_vim_history(false, window, cx));
    assert_eq!(history(cx), Vec::<String>::new(), "both histories are empty");
}

/// Security review #4: leaving a document cancels a save prompt's review
/// there.
#[gpui_kit::test]
fn leaving_a_tab_cancels_its_save_review(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.review_before_save(Box::new(|_, _, _| panic!("the pending action must not run")), window, cx);
        assert!(d.review.is_some());
    });
    view.update_in(cx, |this, window, cx| this.activate(0, 0, window, cx));
    doc.read_with(cx, |d, _| assert!(d.review.is_none(), "cancelled, like Cancel"));
}

/// Security review #6 and #8: a save panel's result goes to the document it
/// was opened for, whichever tab is in front; and if a file was opened into
/// that document meanwhile, nothing is saved.
#[gpui_kit::test]
fn save_as_saves_the_document_it_was_opened_for(cx: &mut TestAppContext) {
    let dir = temp_dir("save-as");
    let plan = dir.join("plan.md");
    std::fs::write(&plan, "the plan").unwrap();
    let (view, cx) = window(cx);
    type_unsaved(&view, "a new draft", cx);
    let draft = front(&view, cx);
    // While the panel is up, the user opens plan.md in another tab...
    let plan_for_tab = plan.clone();
    view.update_in(cx, move |this, window, cx| this.open_in_new_tab(plan_for_tab, window, cx));
    // ...then names the untitled document.
    let target = dir.join("draft.md");
    let target_for_save = target.clone();
    draft.update_in(cx, move |d, window, cx| d.finish_save_as(target_for_save, window, cx, |_, _, _| {}));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "a new draft");
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "the plan", "plan.md untouched");
    draft.read_with(cx, |d, _| assert_eq!(d.file.as_ref(), Some(&target)));
    front(&view, cx).read_with(cx, |d, _| assert_eq!(d.file.as_ref(), Some(&plan), "plan.md's tab still shows it"));

    // #8: a file opened into the untitled document while the panel is up.
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    let blank = front(&view, cx);
    let notes = dir.join("notes.md");
    std::fs::write(&notes, "some notes").unwrap();
    let notes_for_open = notes.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(notes_for_open, window, cx));
    assert_eq!(front(&view, cx), blank, "opened into the same document");
    let wrong = dir.join("wrong.md");
    let wrong_for_save = wrong.clone();
    blank.update_in(cx, move |d, window, cx| {
        d.finish_save_as(wrong_for_save, window, cx, |_, _, _| panic!("must not save"))
    });
    cx.run_until_parked();
    assert!(!wrong.exists(), "notes.md isn't written to the path chosen for the untitled document");
    blank.read_with(cx, |d, _| {
        assert_eq!(d.file.as_ref(), Some(&notes), "the tab still shows notes.md");
        assert!(d.status.as_ref().is_some_and(|s| s.error), "and says why nothing was saved");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Moving a file updates every document showing it, not just the one in
/// front.
#[gpui_kit::test]
fn moved_files_follow_in_background_tabs(cx: &mut TestAppContext) {
    let dir = temp_dir("moved");
    std::fs::create_dir_all(dir.join("old")).unwrap();
    let note = dir.join("old/note.md");
    std::fs::write(&note, "x").unwrap();
    let (view, cx) = window(cx);
    let note_for_tab = note.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(note_for_tab, window, cx));
    let shown = front(&view, cx);
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    let (from, to) = (dir.join("old"), dir.join("new"));
    view.update_in(cx, move |this, window, cx| this.path_moved(&from, &to, window, cx));
    shown.read_with(cx, |d, _| assert_eq!(d.file.as_ref(), Some(&dir.join("new/note.md"))));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Split Right moves the current tab into a group of its own; again joins
/// them.
#[gpui_kit::test]
fn split_right_and_join(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    type_unsaved(&view, "left", cx);
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    type_unsaved(&view, "right", cx);
    let right = front(&view, cx);
    view.update_in(cx, |this, window, cx| this.split_right(&SplitRight, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![1, 1]);
    assert_eq!(front(&view, cx), right, "the moved document has the focus");
    view.read_with(cx, |this, _| assert_eq!(this.focused_group, 1));
    view.update_in(cx, |this, window, cx| this.split_right(&SplitRight, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![2], "joined");
    assert_eq!(front(&view, cx), right);
}

/// Split Right with a single tab starts an empty group; closing a group's
/// last tab removes the group, not the window.
#[gpui_kit::test]
fn a_groups_last_tab_closes_the_group(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.split_right(&SplitRight, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![1, 1]);
    let right = front(&view, cx);
    right.update_in(cx, |d, window, cx| d.request_close(window, cx));
    cx.run_until_parked();
    assert_eq!(tab_counts(&view, cx), vec![1]);
    view.read_with(cx, |this, _| assert_eq!(this.focused_group, 0));
}

/// Open to the Side puts a file in the other group, and each document keeps
/// its own view.
#[gpui_kit::test]
fn side_by_side_documents_keep_their_own_view(cx: &mut TestAppContext) {
    let dir = temp_dir("side");
    let (a, b) = (dir.join("a.md"), dir.join("b.md"));
    std::fs::write(&a, "# A").unwrap();
    std::fs::write(&b, "# B").unwrap();
    let (view, cx) = window(cx);
    let a_for_open = a.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(a_for_open, window, cx));
    let left = front(&view, cx);
    let b_for_side = b.clone();
    view.update_in(cx, move |this, window, cx| this.open_to_the_side(b_for_side, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![1, 1]);
    let right = front(&view, cx);
    right.read_with(cx, |d, _| assert_eq!(d.file.as_ref(), Some(&b)));

    left.update(cx, |d, cx| d.set_layout(Layout::Read, cx));
    right.update(cx, |d, cx| d.set_layout(Layout::Edit, cx));
    left.read_with(cx, |d, _| assert_eq!(d.settings.layout, Layout::Read));
    right.read_with(cx, |d, _| assert_eq!(d.settings.layout, Layout::Edit));

    // Opening a file that's already in the other group goes to it.
    let a_again = a.clone();
    view.update_in(cx, move |this, window, cx| this.open_to_the_side(a_again, window, cx));
    assert_eq!(front(&view, cx), left);
    assert_eq!(tab_counts(&view, cx), vec![1, 1], "no duplicate");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A closed document's event subscription goes with it.
#[gpui_kit::test]
fn closed_documents_leave_nothing_behind(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    for _ in 0..5 {
        view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
        let doc = front(&view, cx);
        doc.update_in(cx, |d, window, cx| d.request_close(window, cx));
        cx.run_until_parked();
    }
    view.read_with(cx, |this, _| {
        assert_eq!(this.all_docs().count(), 1);
        assert_eq!(this.doc_subscriptions.len(), 1, "one subscription per open document");
    });
    // Joining drops the empty side's document, and its subscription.
    view.update_in(cx, |this, window, cx| {
        this.split_right(&SplitRight, window, cx);
        this.split_right(&SplitRight, window, cx);
    });
    view.read_with(cx, |this, _| assert_eq!(this.doc_subscriptions.len(), this.all_docs().count()));
}

/// ⌥⌘← ⌥⌘→ and Vim's Ctrl-W move between the sides.
#[gpui_kit::test]
fn moving_between_sides(cx: &mut TestAppContext) {
    use super::tabs::{FocusLeftSide, FocusRightSide};
    let (view, cx) = window(cx);
    let left = front(&view, cx);
    view.update_in(cx, |this, window, cx| this.split_right(&SplitRight, window, cx));
    let right = front(&view, cx);
    assert_ne!(left, right);
    view.update_in(cx, |this, window, cx| this.focus_left_side(&FocusLeftSide, window, cx));
    assert_eq!(front(&view, cx), left);
    view.update_in(cx, |this, window, cx| this.focus_left_side(&FocusLeftSide, window, cx));
    assert_eq!(front(&view, cx), left, "already leftmost");
    view.update_in(cx, |this, window, cx| this.focus_right_side(&FocusRightSide, window, cx));
    assert_eq!(front(&view, cx), right);
    // Vim's Ctrl-W w, from the document.
    right.update_in(cx, |d, window, cx| d.run_vim_command(Command::FocusSide(crate::vim::Side::Other), window, cx));
    cx.run_until_parked();
    assert_eq!(front(&view, cx), left);
}

/// Vim's reading keys in the Read view: `i` goes to the Edit view, typing;
/// `:` reaches Vim's command line; and other keys never change text.
#[gpui_kit::test]
fn vim_reading_keys(cx: &mut TestAppContext) {
    use crate::nvim::Mode;
    use crate::vim::Key;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("reading");
    let file = dir.join("doc.md");
    std::fs::write(&file, "# Title\n\nSome text.\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    let doc = front(&view, cx);
    doc.update(cx, |d, cx| d.set_layout(Layout::Read, cx));
    cx.run_until_parked();
    doc.read_with(cx, |d, _| assert_eq!(d.vim_status().unwrap().mode.as_ref(), "READ"));

    doc.update_in(cx, |d, window, cx| {
        for key in [Key::Char('d'), Key::Char('d'), Key::Char('x'), Key::Char('p'), Key::Char('3'), Key::Char('j')] {
            d.reader_key(key, window, cx);
        }
        assert_eq!(d.editor.read(cx).value().as_ref(), "# Title\n\nSome text.\n", "nothing changed");
        assert!(!d.dirty);
        d.reader_key(Key::Char(':'), window, cx);
        assert!(d.vim.command_line_open(), ": opens Vim's command line");
        d.reader_key(Key::Esc, window, cx);
        d.reader_key(Key::Char('i'), window, cx);
        assert_eq!(d.settings.layout, Layout::Edit, "i goes to the Edit view");
        assert_eq!(d.vim.mode, Mode::Insert, "ready to type");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review #10: a Vim command half-typed in the editor doesn't
/// survive a trip to the preview and back.
#[gpui_kit::test]
fn half_typed_vim_commands_dont_survive_the_preview(cx: &mut TestAppContext) {
    use crate::vim::Key;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("pending");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one\ntwo\nthree\nfour\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input("d", window, cx);
        assert_eq!(d.vim.pending_keys(), "d");
        d.set_layout(Layout::Read, cx);
        d.reader_key(Key::Char('i'), window, cx);
        d.vim_input("<Esc>", window, cx);
        d.vim_input("j", window, cx);
        assert_eq!(d.editor.read(cx).value().as_ref(), "one\ntwo\nthree\nfour\n", "nothing deleted");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review #11: a closed document is freed, so a save panel still
/// open for it has nothing to save into.
#[gpui_kit::test]
fn a_closed_documents_save_panel_writes_nothing(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    type_unsaved(&view, "short-lived", cx);
    let doc = front(&view, cx);
    let weak = doc.downgrade();
    let id = doc.entity_id();
    drop(doc);
    view.update_in(cx, |this, window, cx| this.remove_doc(id, window, cx));
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "the document is gone, so its panel's completion can't run");
}

/// Open to the Side on a file already open on this side moves it across.
#[gpui_kit::test]
fn open_to_the_side_moves_a_file_from_this_side(cx: &mut TestAppContext) {
    let dir = temp_dir("side-move");
    let (a, b) = (dir.join("a.md"), dir.join("b.md"));
    std::fs::write(&a, "# A").unwrap();
    std::fs::write(&b, "# B").unwrap();
    let (view, cx) = window(cx);
    let (a1, b1) = (a.clone(), b.clone());
    view.update_in(cx, move |this, window, cx| {
        this.open_path(a1, window, cx);
        this.open_in_new_tab(b1, window, cx);
    });
    assert_eq!(tab_counts(&view, cx), vec![2]);
    let b2 = b.clone();
    view.update_in(cx, move |this, window, cx| this.open_to_the_side(b2, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![1, 1], "b.md moved across, nothing left empty");
    let moved = front(&view, cx);
    moved.read_with(cx, |d, _| assert_eq!(d.file.as_ref(), Some(&b)));
    // Typing goes where the menus and ⌘W act: the moved document.
    let editor = moved.read_with(cx, |d, _| d.editor.clone());
    cx.update(|window, cx| assert!(editor.read(cx).focus_handle(cx).is_focused(window), "b.md has the keyboard"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What's saved when mscribe quits comes back the same: groups, tabs, the
/// tab in front of each, the focused group, and each document's view.
/// Untitled documents aren't kept.
#[gpui_kit::test]
fn windows_are_restored_as_they_were(cx: &mut TestAppContext) {
    use crate::settings::ReadingWidth;
    let dir = temp_dir("session");
    let (a, b, c) = (dir.join("a.md"), dir.join("b.md"), dir.join("c.md"));
    for f in [&a, &b, &c] {
        std::fs::write(f, "# x").unwrap();
    }
    let (view, cx) = window(cx);
    let (a1, b1, c1) = (a.clone(), b.clone(), c.clone());
    view.update_in(cx, move |this, window, cx| {
        this.open_path(a1, window, cx);
        this.open_in_new_tab(b1, window, cx);
        this.open_blank_tab(window, cx); // untitled: not kept
        this.open_to_the_side(c1, window, cx);
    });
    let right = front(&view, cx);
    right.update(cx, |d, cx| {
        d.set_layout(Layout::Read, cx);
        d.set_width(ReadingWidth::Wide, cx);
    });
    let bounds = gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds::new(
        gpui_kit::point(gpui_kit::px(10.), gpui_kit::px(20.)),
        gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)),
    ));
    let saved = view.read_with(cx, |this, cx| this.saved(bounds, cx));
    assert_eq!(saved.groups.len(), 2);
    assert_eq!(saved.groups[0].tabs.len(), 2, "the untitled tab isn't kept");
    assert_eq!(saved.focused_group, 1);
    assert_eq!((saved.bounds.x, saved.bounds.width), (10., 1200.));

    // A fresh window, filled from it.
    let (fresh, cx) = cx.add_window_view(|window, cx| MainWindow::new(None, false, window, cx));
    let again = saved.clone();
    fresh.update_in(cx, move |this, window, cx| this.restore(&again, window, cx));
    fresh.read_with(cx, |this, cx| {
        let files: Vec<Vec<_>> =
            this.groups.iter().map(|g| g.tabs.iter().map(|d| d.read(cx).file.clone().unwrap()).collect()).collect();
        assert_eq!(files, vec![vec![a.clone(), b.clone()], vec![c.clone()]]);
        assert_eq!(this.focused_group, 1);
        let right = this.doc().read(cx);
        assert_eq!((right.settings.layout, right.settings.width), (Layout::Read, ReadingWidth::Wide));
        assert_eq!(this.doc_subscriptions.len(), 3, "the starting empty document is gone");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review #12: restored files load in the background. Their tabs
/// show at once, can't be saved over while opening, and a file that's gone
/// drops out.
#[gpui_kit::test]
fn restored_files_load_in_the_background(cx: &mut TestAppContext) {
    use crate::session::{SavedBounds, SavedGroup, SavedTab, SavedWindow, WindowState};
    use crate::settings::ReadingWidth;
    let dir = temp_dir("background");
    let here = dir.join("here.md");
    std::fs::write(&here, "# Here").unwrap();
    let gone = dir.join("gone.md");
    let tab = |file: &std::path::Path| SavedTab {
        file: file.to_path_buf(),
        layout: Layout::Split,
        width: ReadingWidth::Readable,
    };
    let saved = SavedWindow {
        bounds: SavedBounds { x: 0., y: 0., width: 1000., height: 700. },
        state: WindowState::Windowed,
        sidebar_visible: true,
        sidebar_width: Some(333.),
        focused_group: 0,
        groups: vec![SavedGroup { active: 0, tabs: vec![tab(&here), tab(&gone)] }],
    };
    let (view, cx) = window(cx);
    view.update_in(cx, move |this, window, cx| this.restore(&saved, window, cx));
    assert_eq!(view.read_with(cx, |this, _| this.settings.sidebar_width), 333., "its own sidebar width");
    // At once: both tabs, still opening, and nothing can be saved over them.
    assert_eq!(tab_counts(&view, cx), vec![2]);
    let first = front(&view, cx);
    first.update_in(cx, |d, window, cx| {
        assert!(d.loading);
        assert!(!d.dirty, "an opening document has no unsaved changes");
        d.save_then(window, cx, |_, _, _| panic!("must not save while opening"));
    });
    assert_eq!(std::fs::read_to_string(&here).unwrap(), "# Here", "not written over");
    // Then: the file arrives, and the missing one's tab goes.
    cx.run_until_parked();
    assert_eq!(tab_counts(&view, cx), vec![1]);
    first.read_with(cx, |d, cx| {
        assert!(!d.loading);
        assert_eq!(d.editor.read(cx).value().as_ref(), "# Here");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review #14: a restored file that exists but can't be read lets
/// go of its tab, so nothing can be saved over it.
#[gpui_kit::test]
fn an_unreadable_restored_file_is_never_saved_over(cx: &mut TestAppContext) {
    use crate::session::{SavedBounds, SavedGroup, SavedTab, SavedWindow, WindowState};
    use crate::settings::ReadingWidth;
    let dir = temp_dir("unreadable");
    let latin1 = dir.join("latin1.md");
    let bytes = b"caf\xe9 au lait\n".to_vec();
    std::fs::write(&latin1, &bytes).unwrap();
    let saved = SavedWindow {
        bounds: SavedBounds { x: 0., y: 0., width: 1000., height: 700. },
        state: WindowState::Windowed,
        sidebar_visible: true,
        sidebar_width: None,
        focused_group: 0,
        groups: vec![SavedGroup {
            active: 0,
            tabs: vec![SavedTab { file: latin1.clone(), layout: Layout::Split, width: ReadingWidth::Readable }],
        }],
    };
    let (view, cx) = window(cx);
    view.update_in(cx, move |this, window, cx| this.restore(&saved, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        assert!(!d.loading);
        assert_eq!(d.file, None, "let go of the file");
        assert!(!d.dirty);
        assert!(d.status.as_ref().is_some_and(|s| s.error), "and says why");
        // Saving an untitled document asks for a new name: never the old file.
        d.check_disk(window, cx);
        d.save_then(window, cx, |_, _, _| {});
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read(&latin1).unwrap(), bytes, "the file is untouched");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review #15: a file renamed while its tab is opening is read
/// from its new place; one trashed stops the wait.
#[gpui_kit::test]
fn a_file_moved_while_opening_is_followed(cx: &mut TestAppContext) {
    let dir = temp_dir("moved-opening");
    let (old, new) = (dir.join("old.md"), dir.join("new.md"));
    std::fs::write(&old, "# Moving").unwrap();
    let (view, cx) = window(cx);
    let doc = front(&view, cx);
    let opening = old.clone();
    doc.update_in(cx, move |d, window, cx| d.open_in_background(opening, window, cx));
    // Renamed before the read lands.
    std::fs::rename(&old, &new).unwrap();
    let (from, to) = (old.clone(), new.clone());
    view.update_in(cx, move |this, window, cx| this.path_moved(&from, &to, window, cx));
    cx.run_until_parked();
    doc.read_with(cx, |d, cx| {
        assert!(!d.loading, "not stuck on Opening…");
        assert_eq!(d.file.as_ref(), Some(&new));
        assert_eq!(d.editor.read(cx).value().as_ref(), "# Moving");
    });
    // Trashed (cleared) while opening.
    let opening = new.clone();
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    let other = front(&view, cx);
    other.update_in(cx, move |d, window, cx| {
        d.open_in_background(opening, window, cx);
        d.clear_document(window, cx);
    });
    cx.run_until_parked();
    other.read_with(cx, |d, _| assert!(!d.loading, "the wait stopped"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Closing the window's last tab leaves the window, on an empty document;
/// closing that empty tab closes the window.
#[gpui_kit::test]
fn closing_the_last_tab_empties_it(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let dir = temp_dir("last-tab");
    let file = dir.join("notes.md");
    std::fs::write(&file, "# Notes").unwrap();
    view.update_in(cx, |this, window, cx| this.open_path(file.clone(), window, cx));
    let doc = front(&view, cx);
    assert_eq!(doc.read_with(cx, |d, _| d.file.clone()), Some(file));
    let handle = cx.update(|window, _| window.window_handle());

    doc.update_in(cx, |d, window, cx| d.request_close(window, cx));
    assert!(cx.update(|_, cx| cx.windows().contains(&handle)), "the window stays");
    assert_eq!(tab_counts(&view, cx), vec![1]);
    assert!(front(&view, cx).read_with(cx, |d, _| d.is_blank()), "on an empty document");
    let doc_focus = front(&view, cx).read_with(cx, |d, cx| d.focus_handle(cx));
    assert!(cx.update(|window, _| doc_focus.is_focused(window)), "focused, so the start screen's buttons work");

    front(&view, cx).update_in(cx, |d, window, cx| d.request_close(window, cx));
    let open = cx.cx.update(|cx| cx.windows().contains(&handle));
    assert!(!open, "closing the empty tab closes the window");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A document's kind follows its name: renamed from .md to .c it loses the
/// preview; an untitled document (plain text) saved as .md gets it.
#[gpui_kit::test]
fn a_documents_kind_follows_its_name(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let dir = temp_dir("kind");
    let notes = dir.join("notes.md");
    std::fs::write(&notes, "int main;").unwrap();
    view.update_in(cx, |this, window, cx| this.open_path(notes.clone(), window, cx));
    let doc = front(&view, cx);
    assert!(doc.read_with(cx, |d, _| !d.plain_text), "notes.md is Markdown");
    let renamed = dir.join("notes.c");
    std::fs::rename(&notes, &renamed).unwrap();
    let (from, to) = (notes.clone(), renamed.clone());
    view.update_in(cx, move |this, window, cx| this.path_moved(&from, &to, window, cx));
    assert!(doc.read_with(cx, |d, _| d.plain_text), "notes.c has no preview");

    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    type_unsaved(&view, "int x;", cx);
    let draft = front(&view, cx);
    assert!(draft.read_with(cx, |d, _| d.plain_text), "an untitled document is plain text");
    let target = dir.join("draft.md");
    draft.update_in(cx, move |d, window, cx| d.finish_save_as(target, window, cx, |_, _, _| {}));
    assert!(draft.read_with(cx, |d, _| !d.plain_text), "saved as draft.md it's Markdown");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The Open panel takes files and folders: the first file opens here, the
/// others in tabs of their own.
#[gpui_kit::test]
fn open_takes_several_files(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let dir = temp_dir("open-chosen");
    let (a, b) = (dir.join("a.md"), dir.join("b.txt"));
    std::fs::write(&a, "a").unwrap();
    std::fs::write(&b, "b").unwrap();
    let chosen = vec![a.clone(), b.clone()];
    view.update_in(cx, move |this, window, cx| this.open_chosen(chosen, window, cx));
    assert_eq!(tab_counts(&view, cx), vec![2], "the blank tab took the first file");
    let files: Vec<_> =
        view.read_with(cx, |this, cx| this.groups[0].tabs.iter().map(|d| d.read(cx).file.clone()).collect());
    assert_eq!(files, vec![Some(a), Some(b)]);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review: "Don't Save" in a quit or reset that's then cancelled
/// leaves the changes unsaved and asked about next time, not marked saved.
#[gpui_kit::test]
fn dont_save_in_a_cancelled_quit_keeps_the_changes_unsaved(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    type_unsaved(&view, "work in progress", cx);
    let doc = front(&view, cx);
    // As "Don't Save" leaves it, partway through.
    doc.update(cx, |d, _| d.discard_chosen = true);
    view.read_with(cx, |this, cx| {
        assert!(this.any_dirty(cx), "still unsaved");
        assert!(this.unasked(cx).is_none(), "not asked about again in the same quit");
    });
    // Cancelled; the next quit, reset or close starts afresh.
    view.update(cx, |this, cx| this.forget_discard_choices(cx));
    view.read_with(cx, |this, cx| assert_eq!(this.unasked(cx), Some(doc.clone())));
    // An edit after "Don't Save" is asked about too.
    doc.update(cx, |d, _| d.discard_chosen = true);
    type_unsaved(&view, "more work", cx);
    view.read_with(cx, |this, cx| assert_eq!(this.unasked(cx), Some(doc.clone())));
}

/// ⌘W on the only tab, an untitled document with "Don't Save" chosen,
/// closes the window, as it did before "Don't Save" stopped marking it saved.
#[gpui_kit::test]
fn dont_save_on_an_untitled_last_tab_closes_the_window(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    type_unsaved(&view, "scratch", cx);
    let doc = front(&view, cx);
    let handle = cx.update(|window, _| window.window_handle());
    doc.update(cx, |d, _| d.discard_chosen = true);
    let id = doc.entity_id();
    view.update_in(cx, move |this, window, cx| this.remove_doc(id, window, cx));
    let open = cx.cx.update(|cx| cx.windows().contains(&handle));
    assert!(!open, "the window closes");
}

/// Visual block through the document view: Ctrl-V, then `I` types on
/// every line; the block is drawn while selecting.
#[gpui_kit::test]
fn visual_block_through_the_editor(cx: &mut TestAppContext) {
    use crate::nvim::Mode;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("vblock");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        for key in ["<C-v>", "j", "j"] {
            d.vim_input(key, window, cx);
        }
        assert_eq!(d.vim.mode, Mode::VisualBlock, "status: {:?}", d.vim_status().map(|s| s.text));
        assert_eq!(d.vim_block_for_tests(), vec![0..1, 4..5, 8..9]);
        for key in ["I", "-", " ", "<Esc>"] {
            d.vim_input(key, window, cx);
        }
        assert_eq!(d.editor.read(cx).value().as_ref(), "- one\n- two\n- three\n");
        assert_eq!(d.vim.mode, Mode::Normal);
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// How long a Vim key takes through the document view on a large document
/// (run by hand: `cargo test vim_large_document_timing -- --ignored --nocapture`).
#[gpui_kit::test]
#[ignore]
fn vim_large_document_timing(cx: &mut TestAppContext) {
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("vimlarge");
    let file = dir.join("doc.md");
    let text: String = (0..50_000).map(|n| format!("Line {n} of a long document, with some words in it.\n")).collect();
    std::fs::write(&file, &text).unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input("25000G", window, cx);
        for (label, key) in [("edit (x)", "x"), ("move (j)", "j"), ("insert a letter", "ia")] {
            let t = std::time::Instant::now();
            for _ in 0..10 {
                d.vim_input(key, window, cx);
            }
            eprintln!("{label}: {:?} per key", t.elapsed() / 10);
        }
        d.vim_input("<Esc>", window, cx);
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A selection made with the mouse is Visual mode's: it shows as VISUAL,
/// and the next key acts on it.
#[gpui_kit::test]
fn a_mouse_selection_is_visual_mode(cx: &mut TestAppContext) {
    use crate::nvim::Mode;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("mousesel");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one two three\nfour\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input("<Esc>", window, cx);
        // "two " dragged over.
        d.editor.update(cx, |e, cx| e.set_selected_range(4..8, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.vim_status().unwrap().mode.as_ref(), "VISUAL");
        d.vim_input("d", window, cx);
        assert_eq!(d.editor.read(cx).value().as_ref(), "one three\nfour\n");
        assert_eq!(d.vim.mode, Mode::Normal);
        assert_eq!(d.vim_status().unwrap().mode.as_ref(), "NORMAL");
        // Dragged backwards, from "four" to the end of the line above.
        d.editor.update(cx, |e, cx| e.set_selected_range_with_direction(8..14, true, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        d.vim_input("y", window, cx);
        assert_eq!(d.editor.read(cx).cursor(), 8, "y leaves the cursor at the start");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Text from macOS's text input (an input method, a dead key) goes to
/// Neovim once it's typed; while it's being composed, the status bar
/// shows it.
#[gpui_kit::test]
fn input_methods_type_into_vim(cx: &mut TestAppContext) {
    use crate::nvim::Mode;
    use gpui_kit::EntityInputHandler as _;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("ime");
    let file = dir.join("doc.md");
    std::fs::write(&file, "x\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input("i", window, cx);
        assert_eq!(d.vim.mode, Mode::Insert);
        // A dead key (Option-E), then E.
        d.editor.update(cx, |e, cx| e.replace_and_mark_text_in_range(None, "´", None, window, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.vim_status().unwrap().text.as_ref(), "´", "being composed");
        assert_eq!(d.editor.read(cx).value().as_ref(), "x\n", "not in the text yet");
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "é", window, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.editor.read(cx).value().as_ref(), "éx\n");
        assert_eq!(d.vim.composing, None);
        // An input method: composed, then committed; and "<" typed as is.
        d.editor.update(cx, |e, cx| e.replace_and_mark_text_in_range(None, "か", None, window, cx));
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "漢字<", window, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.editor.read(cx).value().as_ref(), "é漢字<x\n");
        // Text with a line break (a text expander's snippet): pasted, so
        // its line break doesn't press Enter on the command line.
        d.vim_input("<Esc>:", window, cx);
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "s/x/y/\n:3", window, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.vim.mode, Mode::CommandLine, "still on the command line");
        assert_eq!(d.editor.read(cx).value().as_ref(), "é漢字<x\n", "nothing ran");
        d.vim_input("<Esc>", window, cx);
        assert_eq!(d.vim.mode, Mode::Normal);
        // In Normal mode, text (the Character Viewer, dictation) is put in
        // the text, not taken as commands.
        d.vim_input("0", window, cx);
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "dd", window, cx));
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, _, cx| {
        assert_eq!(d.editor.read(cx).value().as_ref(), "édd漢字<x\n", "after the cursor, as p puts");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// If Neovim stops (a crash), the next key starts it again, with the
/// document as the editor has it; nothing typed before is lost.
#[gpui_kit::test]
fn vim_survives_neovim_stopping(cx: &mut TestAppContext) {
    use crate::nvim::Mode;
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("nvimcrash");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        for key in ["j", "A", "!", "<Esc>"] {
            d.vim_input(key, window, cx);
        }
        assert_eq!(d.editor.read(cx).value().as_ref(), "one\ntwo!\n");
        d.kill_neovim_for_tests(cx);
        // The next key: a new Neovim, given the text and cursor.
        assert!(d.vim_input("x", window, cx), "status: {:?}", d.vim_status().map(|s| s.text));
        assert_eq!(d.editor.read(cx).value().as_ref(), "one\ntwo\n", "x deleted the !");
        assert_eq!(d.vim.mode, Mode::Normal);
        d.vim_input("ggdd", window, cx);
        assert_eq!(d.editor.read(cx).value().as_ref(), "two\n");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A document's Neovim buffer turned into a terminal: the document keeps
/// its text, says there's no terminal, and Vim carries on with a new buffer.
#[gpui_kit::test]
fn a_terminal_leaves_the_document_alone(cx: &mut TestAppContext) {
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("noterm");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input(":call jobstart(['true'], {'term': v:true})<CR>", window, cx);
        for _ in 0..20 {
            if d.vim_message.is_some() {
                break;
            }
            d.vim_input("", window, cx);
        }
        assert_eq!(d.editor.read(cx).value().as_ref(), "one\ntwo\n");
        assert_eq!(d.vim_message.as_ref().map(|m| m.as_ref()), Some("mscribe's Vim has no terminal"));
        d.vim_input("jdd", window, cx);
        assert_eq!(d.editor.read(cx).value().as_ref(), "one\n");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `gx` on a link goes through mscribe's link handling, as a click in the
/// preview does: a script (relative to the document) isn't run, it's
/// offered to be shown in Finder.
#[gpui_kit::test]
fn gx_follows_links_by_mscribes_rules(cx: &mut TestAppContext) {
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("gx");
    let file = dir.join("doc.md");
    let ran = dir.join("ran");
    let script = dir.join("setup.command");
    std::fs::write(&script, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(&file, "[setup](setup.command)\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.vim_input("f(lgx", window, cx);
    });
    cx.run_until_parked();
    assert!(cx.has_pending_prompt(), "asked about the script, not run");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!ran.exists(), "the script didn't run");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Move to Trash, then ⌘Z: the file is back. A folder is asked about first
/// (Cancel leaves it), and any other key after trashing means ⌘Z is the
/// editor's again. Uses the real Trash; everything comes back.
#[gpui_kit::test]
fn move_to_trash_and_undo(cx: &mut TestAppContext) {
    use gpui_kit::component::input::Undo;
    let dir = temp_dir("trash");
    let file = dir.join("note.md");
    std::fs::write(&file, "keep").unwrap();
    let folder = dir.join("folder");
    std::fs::create_dir_all(folder.join("sub")).unwrap();
    std::fs::write(folder.join("sub/.hidden"), "x").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| window.focus(&this.focus_handle, cx));

    // A file: no question; ⌘Z brings it back.
    let f = file.clone();
    view.update_in(cx, move |this, window, cx| this.trash(f, window, cx));
    cx.run_until_parked();
    assert!(!file.exists(), "trashed");
    cx.dispatch_action(Undo);
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep", "put back");

    // A folder: asked first. Cancel leaves it.
    let f = folder.clone();
    view.update_in(cx, move |this, window, cx| this.trash(f, window, cx));
    cx.run_until_parked();
    assert!(cx.has_pending_prompt(), "asked about the folder");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(folder.exists(), "cancelled");
    let f = folder.clone();
    view.update_in(cx, move |this, window, cx| this.trash(f, window, cx));
    cx.run_until_parked();
    cx.simulate_prompt_answer("Move to Trash");
    cx.run_until_parked();
    assert!(!folder.exists(), "trashed");
    let (_, in_trash) = view.read_with(cx, |this, _| this.trashed.last().cloned()).unwrap();
    // Another key first: ⌘Z no longer puts it back.
    cx.simulate_keystrokes("x");
    cx.dispatch_action(Undo);
    cx.run_until_parked();
    assert!(!folder.exists(), "not put back after another key");
    let trashed = view.read_with(cx, |this, _| this.trashed.clone());
    assert!(trashed.is_empty());
    // Out of the Trash again, and gone.
    crate::trashing::put_back(&in_trash, &folder).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ⌘Z puts a trashed file back even when nothing has the focus (as after
/// the sidebar's right-click menu closes).
#[gpui_kit::test]
fn undo_trash_without_focus(cx: &mut TestAppContext) {
    use gpui_kit::component::input::Undo;
    let dir = temp_dir("trashnofocus");
    let file = dir.join("note.md");
    std::fs::write(&file, "keep").unwrap();
    let (view, cx) = window(cx);
    // As the app has them: app-wide actions, and this as a document window.
    cx.update(|_, cx| super::register_app_actions(cx));
    view.update_in(cx, |_, window, cx| {
        super::windows::register(window.window_handle(), cx.entity().downgrade(), cx);
        window.blur(cx);
    });
    let f = file.clone();
    view.update_in(cx, move |this, window, cx| this.trash(f, window, cx));
    cx.run_until_parked();
    assert!(!file.exists(), "trashed");
    cx.dispatch_action(Undo);
    cx.run_until_parked();
    let left = view.read_with(cx, |this, _| this.trashed.last().cloned());
    if let Some((_, in_trash)) = &left {
        let _ = crate::trashing::put_back(in_trash, &file);
    }
    assert!(left.is_none(), "⌘Z didn't reach the window");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A file name with a hidden character that reverses text (U+202E) is shown
/// visibly in Move to Trash's messages, as everywhere else, even in an
/// error made from the raw path.
#[gpui_kit::test]
fn trash_messages_show_hidden_characters(cx: &mut TestAppContext) {
    use gpui_kit::component::input::Undo;
    let dir = temp_dir("trashbidi");
    let file = dir.join("evil\u{202E}dm.exe");
    std::fs::write(&file, "x").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| window.focus(&this.focus_handle, cx));
    let f = file.clone();
    view.update_in(cx, move |this, window, cx| this.trash(f, window, cx));
    cx.run_until_parked();
    let shown = view.read_with(cx, |this, _| this.status.clone().unwrap().text.to_string());
    assert!(shown.contains("evil<U+202E>dm.exe") && !shown.contains('\u{202E}'), "{shown}");
    // Something new in its place: putting back fails, and says so safely.
    std::fs::write(&file, "new").unwrap();
    let (_, in_trash) = view.read_with(cx, |this, _| this.trashed.last().cloned()).unwrap();
    cx.dispatch_action(Undo);
    cx.run_until_parked();
    let shown = view.read_with(cx, |this, _| this.status.clone().unwrap().text.to_string());
    assert!(shown.contains("something else is at") && shown.contains("<U+202E>") && !shown.contains('\u{202E}'), "{shown}");
    let _ = std::fs::remove_dir_all(&in_trash);
    let _ = std::fs::remove_file(&in_trash);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What macOS protects isn't moved to the Trash, whatever asks: it says so.
#[gpui_kit::test]
fn protected_folders_stay(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    let documents = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("Documents");
    let d = documents.clone();
    view.update_in(cx, move |this, window, cx| this.trash(d, window, cx));
    cx.run_until_parked();
    assert!(documents.exists());
    assert!(!cx.has_pending_prompt(), "not even asked");
    let shown = view.read_with(cx, |this, _| this.status.clone().unwrap().text.to_string());
    assert_eq!(shown, "macOS doesn\u{2019}t allow moving \u{201c}Documents\u{201d} to the Trash");
    assert!(view.read_with(cx, |this, _| this.trashed.is_empty()));
}

/// Named registers, typed as keys as macOS sends them (Shift-' arrives as
/// `"`): "ayy, j, "byy, "ap, "bp.
#[gpui_kit::test]
fn named_registers_by_keystroke(cx: &mut TestAppContext) {
    if crate::nvim::rpc::locate().is_none() {
        return;
    }
    let dir = temp_dir("regs");
    let file = dir.join("doc.md");
    std::fs::write(&file, "one\ntwo\n").unwrap();
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    let open = file.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        window.focus(&d.editor.read(cx).focus_handle(cx), cx);
    });
    cx.run_until_parked();
    for keys in ["\"", "a", "y", "y", "j", "\"", "b", "y", "y", "\"", "a", "p", "\"", "b", "p"] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }
    let text = doc.read_with(cx, |d, cx| d.editor.read(cx).value().to_string());
    assert_eq!(text, "one\ntwo\none\ntwo\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Dragging the sidebar's edge resizes it; a double-click on the edge
/// brings back the usual width. (That the width is kept in the settings is
/// tested in settings.rs: the settings file here is shared by every test.)
#[gpui_kit::test]
fn drag_the_sidebar_edge(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, point, px};
    let (view, cx) = window(cx);
    cx.run_until_parked();
    let y = px(300.);
    let edge = px(272.);
    cx.simulate_mouse_down(point(edge, y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(edge + px(30.), y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(px(350.), y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(px(350.), y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let width = view.read_with(cx, |this, _| this.settings.sidebar_width);
    assert_eq!(width, 350., "follows the pointer");
    // Double-click the edge (now at 350): back to the usual width.
    let edge = px(350.);
    cx.simulate_event(MouseDownEvent {
        position: point(edge, y),
        button: MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent { position: point(edge, y), button: MouseButton::Left, modifiers: Modifiers::none(), click_count: 2 });
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |this, _| this.settings.sidebar_width), 272.);
}

/// Each window keeps its own sidebar width: settings changed in another
/// window don't change it, and it's saved with the window.
#[gpui_kit::test]
fn each_window_keeps_its_sidebar_width(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| {
        this.settings.sidebar_width = 310.;
        let mut elsewhere = this.settings.clone();
        elsewhere.sidebar_width = 450.;
        elsewhere.raise_contrast = !this.settings.raise_contrast;
        let contrast = elsewhere.raise_contrast;
        this.receive_settings(elsewhere, window, cx);
        assert_eq!(this.settings.raise_contrast, contrast, "other settings are taken");
        assert_eq!(this.settings.sidebar_width, 310., "the width isn't");
        let saved = this.saved(window.window_bounds(), cx);
        assert_eq!(saved.sidebar_width, Some(310.));
    });
}

/// Help → mscribe Help opens the first help page in Read view; help pages
/// are read-only, with Vim on or off, can't be saved, and a link to another page
/// opens it read-only too.
#[gpui_kit::test]
fn help_pages_are_read_only(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler as _;
    let index = crate::help::index().expect("help/ in the source");
    let before = std::fs::read_to_string(&index).unwrap();
    let (view, cx) = window(cx);
    cx.update(|_, cx| super::register_app_actions(cx));
    view.update_in(cx, |_, window, cx| super::windows::register(window.window_handle(), cx.entity().downgrade(), cx));
    // Opened with Vim on (it once kept the editor's typing going to Neovim).
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(true, window, cx));
    cx.run_until_parked();
    cx.dispatch_action(super::menus::ShowHelp);
    cx.run_until_parked();
    let doc = front(&view, cx);
    doc.update_in(cx, |d, window, cx| {
        assert_eq!(d.file.as_deref(), Some(index.as_path()));
        assert_eq!(d.settings.layout, Layout::Read);
        assert!(d.is_help());
        // Opened with Vim on: the editor's text input isn't hooked to Vim, or
        // an input method's text in progress would be held for it. (The
        // document's own note of the hook can't tell: losing it was the bug.)
        d.editor.update(cx, |e, cx| e.replace_and_mark_text_in_range(None, "\u{b4}", None, window, cx));
        assert_eq!(d.editor.read(cx).hooked_marked_text(), None, "the editor's input isn't hooked");
        // Typing changes nothing.
        d.set_layout(Layout::Edit, cx);
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "typed", window, cx));
        assert_eq!(d.editor.read(cx).value().as_ref(), before.as_str());
        assert!(!d.dirty);
        // Nor does saving.
        d.save_then(window, cx, |_, _, _| {});
        assert_eq!(d.status.as_ref().map(|s| s.text.to_string()).as_deref(), Some("Help pages can\u{2019}t be changed"));
    });
    // Rename… and Move To… leave it where it is (moving it would take it
    // out of the app).
    for action in ["rename", "move"] {
        view.update_in(cx, |this, window, cx| {
            this.doc().clone().update(cx, |d, _| d.status = None);
            if action == "rename" { this.rename_document(window, cx) } else { this.move_document(window, cx) }
        });
        cx.run_until_parked();
        assert!(index.is_file(), "{action}: still there");
        assert!(!cx.has_pending_prompt());
        let shown = doc.read_with(cx, |d, _| d.status.as_ref().map(|s| s.text.to_string()));
        assert_eq!(shown.as_deref(), Some("Help pages can\u{2019}t be changed"), "{action}");
        assert!(view.read_with(cx, |this, _| this.rename.is_none()), "{action}: no rename field");
    }
    // Vim off: still read-only.
    view.update_in(cx, |this, window, cx| this.set_vim_enabled(false, window, cx));
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert!(!d.vim_active());
        d.editor.update(cx, |e, cx| e.replace_text_in_range(None, "typed", window, cx));
        assert_eq!(d.editor.read(cx).value().as_ref(), before.as_str());
        // A link to another help page: that page, read-only too.
        d.follow_link("Vim%20mode.md", window, cx);
    });
    cx.run_until_parked();
    let page = front(&view, cx);
    page.read_with(cx, |d, _| {
        assert_eq!(d.file.as_ref().and_then(|f| f.file_name()).and_then(|n| n.to_str()), Some("Vim mode.md"));
        assert!(d.is_help());
    });
    assert_eq!(std::fs::read_to_string(&index).unwrap(), before, "the page on disk is untouched");
}

/// Back and Forward: a tab remembers the documents it showed. Following a
/// link and going Back returns; Forward goes again. Unsaved changes are
/// asked about first, and a document open in another tab is shown there.
#[gpui_kit::test]
fn back_and_forward(cx: &mut TestAppContext) {
    use super::tabs::{GoBack, GoForward};
    let dir = temp_dir("history");
    let (a, b, c) = (dir.join("a.md"), dir.join("b.md"), dir.join("c.md"));
    std::fs::write(&a, "[to b](b.md)\n").unwrap();
    std::fs::write(&b, "# B\n").unwrap();
    std::fs::write(&c, "# C\n").unwrap();
    let (view, cx) = window(cx);
    let file = |view: &Entity<MainWindow>, cx: &mut VisualTestContext| {
        front(view, cx).read_with(cx, |d, _| d.file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()))
    };
    let open = a.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    // Follow the link: b, in the same tab.
    front(&view, cx).update_in(cx, |d, window, cx| d.follow_link("b.md", window, cx));
    cx.run_until_parked();
    assert_eq!(file(&view, cx).as_deref(), Some("b.md"));
    assert_eq!(tab_counts(&view, cx), vec![1]);
    // Back: a. Forward: b.
    view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
    cx.run_until_parked();
    assert_eq!(file(&view, cx).as_deref(), Some("a.md"));
    front(&view, cx).read_with(cx, |d, _| assert!(d.back.is_empty() && d.forward.len() == 1));
    view.update_in(cx, |this, window, cx| this.go_forward(&GoForward, window, cx));
    cx.run_until_parked();
    assert_eq!(file(&view, cx).as_deref(), Some("b.md"));
    // Opening another document clears Forward.
    view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
    cx.run_until_parked();
    let open = c.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(open, window, cx));
    cx.run_until_parked();
    front(&view, cx).read_with(cx, |d, _| {
        assert_eq!(d.back.iter().filter_map(|p| p.file.file_name()).collect::<Vec<_>>(), vec!["a.md"]);
        assert!(d.forward.is_empty(), "a new way forward");
    });
    // Unsaved changes: asked first; Cancel stays.
    type_unsaved(&view, "edited", cx);
    view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
    cx.run_until_parked();
    assert!(cx.has_pending_prompt(), "asked about unsaved changes");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(file(&view, cx).as_deref(), Some("c.md"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Back to a document open in another tab shows that tab: one file never
/// has two editors.
#[gpui_kit::test]
fn back_to_a_document_open_elsewhere(cx: &mut TestAppContext) {
    use super::tabs::GoBack;
    let dir = temp_dir("history2");
    let (a, b) = (dir.join("a.md"), dir.join("b.md"));
    std::fs::write(&a, "# A\n").unwrap();
    std::fs::write(&b, "# B\n").unwrap();
    let (view, cx) = window(cx);
    let (oa, ob, oa2) = (a.clone(), b.clone(), a.clone());
    view.update_in(cx, move |this, window, cx| this.open_path(oa, window, cx));
    cx.run_until_parked();
    view.update_in(cx, move |this, window, cx| this.open_path(ob, window, cx));
    cx.run_until_parked();
    // a, in a tab of its own too; then Back from b's tab.
    view.update_in(cx, move |this, window, cx| this.open_in_new_tab(oa2, window, cx));
    cx.run_until_parked();
    view.update_in(cx, |this, window, cx| this.activate(0, 0, window, cx));
    view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
    cx.run_until_parked();
    assert_eq!(tab_counts(&view, cx), vec![2], "no third tab");
    let shown = front(&view, cx).read_with(cx, |d, _| d.file.clone());
    assert_eq!(shown.as_deref(), Some(a.as_path()), "a's own tab");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Back returns to where the document was read, in Edit and Read view, and
/// a jump to a heading in the same document is a place to come back from.
#[gpui_kit::test]
fn back_returns_to_where_you_were(cx: &mut TestAppContext) {
    use super::tabs::{GoBack, GoForward};
    let dir = temp_dir("history-places");
    let (a, b) = (dir.join("a.md"), dir.join("b.md"));
    let mut long = String::from("[to b](b.md) [to the end](#the-end)\n\n");
    for i in 1..=200 {
        long.push_str(&format!("Paragraph {i} of a long document.\n\n"));
    }
    long.push_str("# The end\n\nDone.\n");
    std::fs::write(&a, &long).unwrap();
    std::fs::write(&b, "# B\n").unwrap();
    let (view, cx) = window(cx);
    let oa = a.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(oa, window, cx));
    cx.run_until_parked();
    let top = |view: &Entity<MainWindow>, cx: &mut VisualTestContext| {
        front(view, cx).update(cx, |d, cx| d.place(cx).map(|p| p.line).unwrap_or(-1.0))
    };
    for layout in [Layout::Edit, Layout::Read] {
        front(&view, cx).update_in(cx, |d, window, cx| {
            d.set_layout(layout, cx);
            d.scroll_to_line(240.0, 30, window, cx);
        });
        cx.run_until_parked();
        let before = top(&view, cx);
        assert!(before > 200.0, "{layout:?}: scrolled down ({before})");
        // Another document, then Back.
        front(&view, cx).update_in(cx, |d, window, cx| d.follow_link("b.md", window, cx));
        cx.run_until_parked();
        view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
        cx.run_until_parked();
        // As time passes in the app: the document is parsed and laid out.
        for _ in 0..60 {
            cx.executor().advance_clock(std::time::Duration::from_millis(16));
            cx.run_until_parked();
        }
        let after = top(&view, cx);
        assert!((after - before).abs() < 2.0, "{layout:?}: back where it was ({before} → {after})");
    }
    // A link to a heading that isn't there: nothing to go back to.
    let before = front(&view, cx).read_with(cx, |d, _| d.back.len());
    front(&view, cx).update_in(cx, |d, window, cx| d.follow_link("#no-such-heading", window, cx));
    cx.run_until_parked();
    assert_eq!(front(&view, cx).read_with(cx, |d, _| d.back.len()), before, "no place for a missing heading");
    // A heading in the same document: Back returns to the top, Forward to
    // the heading.
    front(&view, cx).update_in(cx, |d, window, cx| {
        d.set_layout(Layout::Edit, cx);
        d.scroll_to_line(0.0, 30, window, cx);
    });
    cx.run_until_parked();
    front(&view, cx).update_in(cx, |d, window, cx| d.follow_link("#the-end", window, cx));
    cx.run_until_parked();
    let at_heading = top(&view, cx);
    assert!(at_heading > 300.0, "at the heading ({at_heading})");
    view.update_in(cx, |this, window, cx| this.go_back(&GoBack, window, cx));
    cx.run_until_parked();
    assert!(top(&view, cx) < 2.0, "back to the top ({})", top(&view, cx));
    view.update_in(cx, |this, window, cx| this.go_forward(&GoForward, window, cx));
    cx.run_until_parked();
    assert!((top(&view, cx) - at_heading).abs() < 2.0, "forward to the heading ({})", top(&view, cx));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Saving never writes over changes another app made that mscribe hasn't
/// caught up with (the watcher can be late or miss them): it shows the
/// changed bar instead. Keep My Version then saves as asked.
#[gpui_kit::test]
fn saving_never_overwrites_another_apps_changes(cx: &mut TestAppContext) {
    let dir = temp_dir("save-over-theirs");
    let file = dir.join("notes.md");
    std::fs::write(&file, "# Notes\n").unwrap();
    let (view, cx) = window(cx);
    let doc = front(&view, cx);
    let opening = file.clone();
    doc.update_in(cx, move |d, window, cx| d.open_in_background(opening, window, cx));
    cx.run_until_parked();
    type_unsaved(&view, "# Notes\nmine\n", cx);
    // Another app writes; no watcher event reaches mscribe.
    std::fs::write(&file, "# Notes\ntheirs\n").unwrap();
    doc.update_in(cx, |d, window, cx| d.save_then(window, cx, |_, _, _| panic!("saved")));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\ntheirs\n", "their changes are kept");
    doc.update_in(cx, |d, window, cx| {
        assert!(matches!(d.disk_notice, Some(super::DiskNotice::Changed(_))), "the changed bar shows");
        assert!(d.status.as_ref().is_some_and(|s| s.error), "and says why it wasn't saved");
        assert!(d.dirty);
        assert_eq!(d.editor.read(cx).value().as_ref(), "# Notes\nmine\n", "my edits are kept too");
        // Keep My Version: now the save goes ahead.
        d.keep_my_version(window, cx);
        d.save_then(window, cx, |_, _, _| {});
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\nmine\n");

    // With no edits of mine, a save just reloads theirs.
    std::fs::write(&file, "# Notes\ntheirs again\n").unwrap();
    doc.update_in(cx, |d, window, cx| d.save_then(window, cx, |_, _, _| panic!("saved")));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\ntheirs again\n");
    doc.read_with(cx, |d, cx| {
        assert_eq!(d.editor.read(cx).value().as_ref(), "# Notes\ntheirs again\n");
        assert!(!d.dirty);
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review of the save check: a file another app rewrote in
/// another encoding (or that can't be read for a moment) isn't taken for
/// a deleted one, so a save can't write over it. Keep My Version can.
#[gpui_kit::test]
fn a_file_that_cant_be_read_back_isnt_saved_over(cx: &mut TestAppContext) {
    let dir = temp_dir("save-over-unreadable");
    let file = dir.join("notes.md");
    std::fs::write(&file, "# Notes\n").unwrap();
    let (view, cx) = window(cx);
    let doc = front(&view, cx);
    let opening = file.clone();
    doc.update_in(cx, move |d, window, cx| d.open_in_background(opening, window, cx));
    cx.run_until_parked();
    type_unsaved(&view, "# Notes\nmine\n", cx);
    // Rewritten as UTF-16; the watcher reports it.
    let utf16 = vec![0xFF, 0xFE, b'#', 0, b' ', 0, b'N', 0];
    std::fs::write(&file, &utf16).unwrap();
    doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert!(matches!(d.disk_notice, Some(super::DiskNotice::Unreadable(..))), "not called deleted");
        assert!(d.disk_text.is_some(), "what we last saved is kept");
        d.save_then(window, cx, |_, _, _| panic!("saved"));
    });
    cx.run_until_parked();
    assert!(doc.read_with(cx, |d, _| d.status.as_ref().is_some_and(|s| s.error)), "says why it wasn't saved");
    assert_eq!(std::fs::read(&file).unwrap(), utf16, "their file is untouched");
    // Keep My Version is for the version that was seen: rewritten again
    // before saving, it's asked about again.
    let utf16_again = vec![0xFF, 0xFE, b'#', 0, b' ', 0, b'X', 0, b'Y', 0];
    doc.update_in(cx, |d, window, cx| d.keep_my_version(window, cx));
    std::fs::write(&file, &utf16_again).unwrap();
    doc.update_in(cx, |d, window, cx| d.save_then(window, cx, |_, _, _| panic!("saved")));
    cx.run_until_parked();
    assert_eq!(std::fs::read(&file).unwrap(), utf16_again, "the newer version is untouched");
    std::fs::write(&file, &utf16).unwrap();
    doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
    cx.run_until_parked();
    // Choosing to replace it does, even after coming back to the tab
    // (which checks the file again).
    doc.update_in(cx, |d, window, cx| {
        d.keep_my_version(window, cx);
        d.check_disk(window, cx);
    });
    cx.run_until_parked();
    doc.update_in(cx, |d, window, cx| {
        assert!(d.disk_notice.is_none(), "the choice still holds");
        d.save_then(window, cx, |_, _, _| {});
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Notes\nmine\n");
    // That choice was for one save: rewritten again, it's refused again.
    std::fs::write(&file, &utf16).unwrap();
    doc.update_in(cx, |d, window, cx| d.save_then(window, cx, |_, _, _| panic!("saved")));
    cx.run_until_parked();
    assert_eq!(std::fs::read(&file).unwrap(), utf16);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Saving checks and writes in the background (a file on a server that
/// has dropped off can't hang the window). Edits made meanwhile stay
/// unsaved, aren't taken for another app's, and a second save waits for
/// the first, then writes them.
#[gpui_kit::test]
fn saving_in_the_background_keeps_later_edits(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    let dir = temp_dir("save-background");
    let file = dir.join("notes.md");
    std::fs::write(&file, "start\n").unwrap();
    let (view, cx) = window(cx);
    let doc = front(&view, cx);
    let opening = file.clone();
    doc.update_in(cx, move |d, window, cx| d.open_in_background(opening, window, cx));
    cx.run_until_parked();

    // Typed while the save is under way, and a check reported meanwhile.
    type_unsaved(&view, "first\n", cx);
    doc.update_in(cx, |d, window, cx| d.save_then(window, cx, |_, _, _| {}));
    type_unsaved(&view, "second\n", cx);
    doc.update_in(cx, |d, window, cx| d.check_disk(window, cx));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "first\n");
    doc.read_with(cx, |d, cx| {
        assert!(d.disk_notice.is_none(), "our own save isn't another app's change");
        assert!(d.dirty, "the later edit is still unsaved");
        assert_eq!(d.editor.read(cx).value().as_ref(), "second\n");
    });

    // A second save asked for while one is under way runs after it.
    let ran = Rc::new(Cell::new(0));
    let (first, second) = (ran.clone(), ran.clone());
    type_unsaved(&view, "third\n", cx);
    doc.update_in(cx, move |d, window, cx| {
        d.save_then(window, cx, move |_, _, _| first.set(first.get() + 1));
        d.editor.update(cx, |e, cx| e.set_value("fourth\n", window, cx));
        d.update_dirty(window, cx);
        d.save_then(window, cx, move |_, _, _| second.set(second.get() + 10));
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "fourth\n");
    assert_eq!(ran.get(), 11, "each save's follow-up ran once");
    assert!(doc.read_with(cx, |d, _| !d.dirty && d.disk_notice.is_none()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Security review of background saving: "Save" in the close prompt
/// closes only if nothing was typed while it saved; otherwise it asks
/// again, so those edits can't be lost.
#[gpui_kit::test]
fn edits_typed_while_saving_are_asked_about_before_closing(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    let dir = temp_dir("save-then-close");
    let file = dir.join("notes.md");
    std::fs::write(&file, "start\n").unwrap();
    let (view, cx) = window(cx);
    let doc = front(&view, cx);
    let opening = file.clone();
    doc.update_in(cx, move |d, window, cx| d.open_in_background(opening, window, cx));
    cx.run_until_parked();
    type_unsaved(&view, "saved\n", cx);
    let closed = Rc::new(Cell::new(false));
    let close = closed.clone();
    doc.update_in(cx, move |d, window, cx| {
        d.save_then(window, cx, move |d, _, _| {
            assert!(!d.dirty, "never closed with unsaved edits");
            close.set(true);
        });
        // Typed while it saves.
        d.editor.update(cx, |e, cx| e.set_value("saved\nand more\n", window, cx));
        d.update_dirty(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "saved\n");
    assert!(!closed.get(), "not closed");
    assert!(cx.has_pending_prompt(), "asked about the newer edits");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(!closed.get());
    doc.read_with(cx, |d, cx| {
        assert!(d.dirty);
        assert_eq!(d.editor.read(cx).value().as_ref(), "saved\nand more\n");
    });

    // Closed or replaced while saving: the next document's save isn't
    // held up by (or queued behind) the old one.
    doc.update_in(cx, |d, window, cx| {
        d.save_then(window, cx, |_, _, _| {});
        assert!(d.saving);
        d.clear_document(window, cx);
        assert!(!d.saving, "the old save is let go of");
    });
    cx.run_until_parked();
    doc.read_with(cx, |d, _| assert!(!d.saving && d.file.is_none()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A tab's Show in Sidebar brings the tab to the front, shows the sidebar's
/// folder tree, opens the folders the file is in and scrolls to its row.
#[gpui_kit::test]
fn show_in_sidebar_opens_folders_and_scrolls(cx: &mut TestAppContext) {
    let dir = temp_dir("show-in-sidebar");
    let deep = dir.join("z-notes/2026");
    std::fs::create_dir_all(&deep).unwrap();
    for n in 0..80 {
        std::fs::write(dir.join(format!("filler-{n:02}.md")), "x").unwrap();
        std::fs::write(deep.join(format!("day-{n:02}.md")), "x").unwrap();
    }
    let (file, hidden) = (deep.join("day-70.md"), dir.join(".secret.md"));
    std::fs::write(&hidden, "x").unwrap();
    let (view, cx) = window(cx);
    let (root, open, open_hidden) = (dir.clone(), file.clone(), hidden.clone());
    view.update_in(cx, move |this, window, cx| {
        this.add_folder_paths(vec![root], cx);
        this.open_path(open, window, cx);
        this.open_in_new_tab(open_hidden, window, cx);
        this.settings.sidebar_visible = false;
        this.files_search.active = true;
    });
    cx.run_until_parked();
    let ids = view.read_with(cx, |this, _| this.all_docs().map(|d| d.entity_id()).collect::<Vec<_>>());
    assert_eq!(ids.len(), 2);

    let shown = file.clone();
    view.update_in(cx, |this, window, cx| this.show_tab_in_sidebar(ids[0], shown, window, cx));
    cx.run_until_parked();
    assert_eq!(front(&view, cx).entity_id(), ids[0], "its tab is in front, so its row is highlighted");
    view.read_with(cx, |this, _| {
        assert!(this.settings.sidebar_visible && !this.files_search.active);
        assert!(this.expanded.contains(&deep) && this.expanded.contains(deep.parent().unwrap()));
        assert!(this.show_in_tree.is_none(), "found");
        assert!(this.status.is_none());
        let scrolled = this.tree_scroll.offset().y;
        assert!(scrolled < gpui_kit::px(0.), "scrolled down to it: {scrolled:?}");
    });

    // Hidden files off: there's no row, and it says so.
    view.update_in(cx, |this, window, cx| this.show_tab_in_sidebar(ids[1], hidden, window, cx));
    cx.run_until_parked();
    let status = view.read_with(cx, |this, _| this.status.clone().unwrap().text.to_string());
    assert!(status.contains("hidden files"), "{status}");

    // The folder is removed before it's been read: the request goes too.
    view.update_in(cx, |this, window, cx| {
        this.show_in_sidebar(file, cx);
        assert!(this.show_in_tree.is_some());
        this.remove_folder(&dir, window, cx);
    });
    cx.run_until_parked();
    view.read_with(cx, |this, _| assert!(this.folders.is_empty() && this.show_in_tree.is_none()));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What the tab and sidebar menus copy.
#[gpui_kit::test]
fn paths_to_copy(cx: &mut TestAppContext) {
    let dir = temp_dir("paths-to-copy");
    let (view, cx) = window(cx);
    let root = dir.clone();
    view.update_in(cx, move |this, _, cx| this.add_folder_paths(vec![root], cx));
    cx.run_until_parked();
    view.read_with(cx, |this, _| {
        let inside = dir.join("a/b.md");
        assert_eq!(this.paths_to_copy(&inside), (Some(inside.display().to_string()), Some("a/b.md".into())));
        let outside = std::path::Path::new("/elsewhere/c.md");
        assert_eq!(this.paths_to_copy(outside), (Some("/elsewhere/c.md".into()), None));
        assert_eq!(this.paths_to_copy(&dir), (Some(dir.display().to_string()), None), "the folder itself");
        assert_eq!(this.paths_to_copy(&dir.join("a\nrm -rf x.md")), (None, None), "control characters");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
