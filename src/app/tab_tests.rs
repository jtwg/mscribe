//! Tabs and closing, in headless test windows with a real MainWindow
//! (settings, themes and history go to a temporary folder under test).

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::MainWindow;
use crate::vim::Command;

fn window(cx: &mut TestAppContext) -> (Entity<MainWindow>, &mut VisualTestContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
    });
    let (view, cx) = cx.add_window_view(|window, cx| MainWindow::new(None, false, window, cx));
    (view, cx)
}

/// Make the active tab a document with unsaved text.
fn type_unsaved(view: &Entity<MainWindow>, text: &str, cx: &mut VisualTestContext) {
    let text = text.to_string();
    view.update_in(cx, |this, window, cx| {
        this.editor.update(cx, |e, cx| e.set_value(text, window, cx));
        this.update_dirty(window, cx);
    });
}

/// Security review #1: Vim's :q in a clean tab closes that tab only; the
/// other tab's unsaved changes stay.
#[gpui_kit::test]
fn vim_quit_closes_only_its_tab(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    type_unsaved(&view, "unsaved work", cx);
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    view.read_with(cx, |this, _| assert_eq!((this.tabs.len(), this.active_tab), (2, 1)));

    for command in [Command::Quit, Command::ForceQuit] {
        view.update_in(cx, |this, window, cx| {
            if this.tabs.len() == 1 {
                this.open_blank_tab(window, cx);
            }
            this.run_vim_command(command.clone(), window, cx);
        });
        view.read_with(cx, |this, cx| {
            assert_eq!(this.tabs.len(), 1, "{command:?} closed just its tab");
            assert!(this.dirty, "the other tab's changes are still there");
            assert_eq!(this.editor.read(cx).value().as_ref(), "unsaved work");
        });
    }
}

/// Security review #3: turning history off forgets it in every tab.
#[gpui_kit::test]
fn history_off_forgets_every_tab(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| {
        this.vim.ex_history.push("s/secret/x/".into());
        this.open_blank_tab(window, cx);
        this.vim.search_history.push("password".into());
        this.set_remember_vim_history(false, cx);
    });
    view.update_in(cx, |this, window, cx| {
        assert!(this.vim.search_history.is_empty());
        this.activate_tab(0, window, cx);
        assert!(this.vim.ex_history.is_empty(), "the parked tab's history is gone too");
    });
}

/// Security review #4: leaving a tab cancels a save prompt's review there.
#[gpui_kit::test]
fn leaving_a_tab_cancels_its_save_review(cx: &mut TestAppContext) {
    let (view, cx) = window(cx);
    view.update_in(cx, |this, window, cx| {
        this.open_blank_tab(window, cx);
        this.review_before_save(Box::new(|_, _, _| panic!("the pending action must not run")), window, cx);
        assert!(this.review.is_some());
        this.activate_tab(0, window, cx);
        this.activate_tab(1, window, cx);
        assert!(this.review.is_none(), "cancelled, like Cancel");
    });
}

/// A folder of its own for each test's files.
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mscribe-tab-tests-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Security review #6: the save panel doesn't block the window. If another
/// tab is chosen while it's open, the untitled document is still the one
/// saved, to the chosen path, and the other tab is untouched.
#[gpui_kit::test]
fn save_as_saves_the_document_it_was_opened_for(cx: &mut TestAppContext) {
    let dir = temp_dir("save-as");
    let plan = dir.join("plan.md");
    std::fs::write(&plan, "the plan").unwrap();
    let (view, cx) = window(cx);
    type_unsaved(&view, "a new draft", cx);
    let draft = view.read_with(cx, |this, _| this.editor.entity_id());
    // The user opens plan.md in another tab while the panel is up...
    let plan_for_tab = plan.clone();
    view.update_in(cx, move |this, window, cx| this.open_in_new_tab(plan_for_tab, window, cx));
    // ...then names the untitled document.
    let target = dir.join("draft.md");
    let target_for_save = target.clone();
    view.update_in(cx, move |this, window, cx| this.finish_save_as(draft, target_for_save, window, cx, |_, _, _| {}));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "a new draft");
    assert_eq!(std::fs::read_to_string(&plan).unwrap(), "the plan", "plan.md untouched");
    view.read_with(cx, |this, _| {
        assert_eq!(this.tab_file(0), Some(target.clone()), "the draft's tab has the new name");
        assert_eq!(this.tab_file(1), Some(plan.clone()), "plan.md's tab still shows plan.md");
    });
    // A tab closed before the panel closes: nothing is saved.
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    type_unsaved(&view, "short-lived", cx);
    let closed = view.read_with(cx, |this, _| this.editor.entity_id());
    view.update_in(cx, |this, window, cx| {
        this.dirty = false;
        this.remove_active_tab(window, cx);
    });
    let never = dir.join("never.md");
    let never_for_save = never.clone();
    view.update_in(cx, move |this, window, cx| {
        this.finish_save_as(closed, never_for_save, window, cx, |_, _, _| panic!("nothing to save"))
    });
    assert!(!never.exists(), "a closed tab's save writes nothing");

    // Security review #8: a file opened into the untitled tab (which reuses
    // its editor) while the panel is up isn't saved over.
    view.update_in(cx, |this, window, cx| this.open_blank_tab(window, cx));
    let blank = view.read_with(cx, |this, _| this.editor.entity_id());
    let notes = dir.join("notes.md");
    std::fs::write(&notes, "some notes").unwrap();
    let notes_for_open = notes.clone();
    view.update_in(cx, move |this, window, cx| this.open_path(notes_for_open, window, cx));
    view.read_with(cx, |this, _| assert_eq!(this.editor.entity_id(), blank, "the same editor, now showing notes.md"));
    let wrong = dir.join("wrong.md");
    let wrong_for_save = wrong.clone();
    view.update_in(cx, move |this, window, cx| {
        this.finish_save_as(blank, wrong_for_save, window, cx, |_, _, _| panic!("must not save"))
    });
    assert!(!wrong.exists(), "notes.md isn't written to the path chosen for the untitled document");
    view.read_with(cx, |this, _| {
        assert_eq!(this.file.as_ref(), Some(&notes), "the tab still shows notes.md");
        assert!(this.status.as_ref().is_some_and(|s| s.error), "and says why nothing was saved");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Moving a file updates every tab showing it, not just the active one.
#[gpui_kit::test]
fn moved_files_follow_in_background_tabs(cx: &mut TestAppContext) {
    let dir = temp_dir("moved");
    std::fs::create_dir_all(dir.join("old")).unwrap();
    let note = dir.join("old/note.md");
    std::fs::write(&note, "x").unwrap();
    let (view, cx) = window(cx);
    let note_for_tab = note.clone();
    view.update_in(cx, move |this, window, cx| {
        this.open_in_new_tab(note_for_tab, window, cx);
        this.open_blank_tab(window, cx);
    });
    let (from, to) = (dir.join("old"), dir.join("new"));
    view.update_in(cx, move |this, window, cx| this.path_moved(&from, &to, window, cx));
    view.read_with(cx, |this, _| {
        let tab = (0..this.tabs.len()).find(|&i| this.tab_file(i).is_some()).unwrap();
        assert_eq!(this.tab_file(tab), Some(dir.join("new/note.md")));
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
