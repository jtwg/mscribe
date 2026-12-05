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
