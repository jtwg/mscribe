//! Tabs: several documents in one window.
//!
//! The active tab's document lives in the window's own fields, so all the
//! document code works on "the current document" as before. The other tabs'
//! documents are parked in `Doc`s and swapped in when their tab is chosen.
//! Each keeps its own editor (with its undo history), preview, scroll
//! position, find, Vim state and review.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::h_flex;
use gpui_kit::component::input::{EditorState, InputEvent, RangeDecorationCollection};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::text::TextViewState;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{DiskNotice, MainWindow, find, review, scroll_sync};
use crate::settings::Settings;
use crate::vim::{Vim, history::History};

actions!(mscribe, [NewTab, CloseTab, ShowNextTab, ShowPreviousTab, MoveTabToNewWindow]);

/// A document in a tab that isn't the active one.
pub(super) struct Doc {
    file: Option<PathBuf>,
    dirty: bool,
    disk_text: Option<String>,
    disk_notice: Option<DiskNotice>,
    editor: Entity<EditorState>,
    preview: Entity<TextViewState>,
    preview_scroll: ScrollHandle,
    pending_anchor: Option<String>,
    plain_text: bool,
    vim: Vim,
    vim_head: usize,
    vim_message: Option<SharedString>,
    block_cursor: Option<RangeDecorationCollection>,
    block_cursor_at: Option<std::ops::Range<usize>>,
    vim_undo: History,
    find: find::FindState,
    scroll_sync: scroll_sync::ScrollSync,
    review: Option<review::Review>,
    subscriptions: Vec<Subscription>,
}

/// A tab being dragged to a new place.
#[derive(Clone)]
struct DraggedTab {
    ix: usize,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .rounded_md()
            .bg(cx.theme().background)
            .border_1()
            .border_color(cx.theme().border)
            .text_sm()
            .child(self.title.clone())
    }
}

/// A document's editor and preview, and the subscriptions that keep the
/// window in step with them.
pub(super) fn new_editor(
    settings: &Settings,
    window: &mut Window,
    cx: &mut Context<MainWindow>,
) -> (Entity<EditorState>, Entity<TextViewState>, Vec<Subscription>) {
    let editor = cx.new(|cx| {
        EditorState::new(window, cx)
            .language("markdown")
            .soft_wrap(settings.wrap_lines)
            .line_number(settings.show_line_numbers)
    });
    let preview = cx.new(|cx| TextViewState::markdown("", cx));
    let subs = vec![
        cx.subscribe_in(&editor, window, |this, editor, event: &InputEvent, window, cx| {
            // Only the active tab's editor can change.
            if let InputEvent::Change = event
                && *editor == this.editor
            {
                this.sync_text_changed();
                this.sync_preview(cx);
                this.update_dirty(window, cx);
            }
        }),
        // Keyboard scrolling in the editor (paging, moving the cursor).
        cx.observe_in(&editor, window, |this, editor, window, cx| {
            if editor == this.editor {
                this.editor_maybe_scrolled(window, cx);
            }
        }),
        // Mouse clicks and other editor-side moves: keep Vim's block cursor
        // in step.
        cx.observe(&editor, |this, editor, cx| {
            if editor == this.editor {
                this.sync_vim_cursor(cx);
            }
        }),
    ];
    (editor, preview, subs)
}

impl MainWindow {
    /// Swap the window's current document with `doc`, returning the one that
    /// was current.
    fn swap_doc(&mut self, mut doc: Doc) -> Doc {
        use std::mem::swap;
        swap(&mut self.file, &mut doc.file);
        swap(&mut self.dirty, &mut doc.dirty);
        swap(&mut self.disk_text, &mut doc.disk_text);
        swap(&mut self.disk_notice, &mut doc.disk_notice);
        swap(&mut self.editor, &mut doc.editor);
        swap(&mut self.preview, &mut doc.preview);
        swap(&mut self.preview_scroll, &mut doc.preview_scroll);
        swap(&mut self.pending_anchor, &mut doc.pending_anchor);
        swap(&mut self.plain_text, &mut doc.plain_text);
        swap(&mut self.vim, &mut doc.vim);
        swap(&mut self.vim_head, &mut doc.vim_head);
        swap(&mut self.vim_message, &mut doc.vim_message);
        swap(&mut self.block_cursor, &mut doc.block_cursor);
        swap(&mut self.block_cursor_at, &mut doc.block_cursor_at);
        swap(&mut self.vim_undo, &mut doc.vim_undo);
        swap(&mut self.find, &mut doc.find);
        swap(&mut self.scroll_sync, &mut doc.scroll_sync);
        swap(&mut self.review, &mut doc.review);
        swap(&mut self.doc_subscriptions, &mut doc.subscriptions);
        doc
    }

    /// A new, empty document.
    fn empty_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Doc {
        let (editor, preview, subscriptions) = new_editor(&self.settings, window, cx);
        Doc {
            file: None,
            dirty: false,
            disk_text: None,
            disk_notice: None,
            editor,
            preview,
            preview_scroll: ScrollHandle::new(),
            pending_anchor: None,
            plain_text: false,
            vim: super::vim_adapter::new_vim(),
            vim_head: 0,
            vim_message: None,
            block_cursor: None,
            block_cursor_at: None,
            vim_undo: History::default(),
            find: find::FindState::default(),
            scroll_sync: scroll_sync::ScrollSync::default(),
            review: None,
            subscriptions,
        }
    }

    /// Whether any tab has unsaved changes.
    pub(super) fn any_dirty(&self) -> bool {
        self.dirty || self.tabs.iter().flatten().any(|d| d.dirty)
    }

    /// The active tab is an empty, unchanged document.
    pub(super) fn tab_is_blank(&self) -> bool {
        self.file.is_none() && !self.dirty
    }

    /// The tab showing `path`, if any.
    pub(super) fn tab_with_file(&self, path: &std::path::Path) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| match &self.tabs[i] {
            None => self.file.as_deref() == Some(path),
            Some(doc) => doc.file.as_deref() == Some(path),
        })
    }

    /// The tab whose document uses `editor` (each document has its own).
    pub(super) fn tab_with_editor(&self, editor: EntityId) -> Option<usize> {
        (0..self.tabs.len()).find(|&i| match &self.tabs[i] {
            None => self.editor.entity_id() == editor,
            Some(doc) => doc.editor.entity_id() == editor,
        })
    }

    /// A file or folder moved: parked tabs showing it, or a file inside it,
    /// follow it to the new path.
    pub(super) fn parked_paths_moved(&mut self, from: &std::path::Path, to: &std::path::Path) {
        for doc in self.tabs.iter_mut().flatten() {
            if let Some(file) = &doc.file
                && let Ok(rest) = file.strip_prefix(from)
            {
                doc.file = Some(if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) });
            }
        }
    }

    /// The file shown in tab `ix` (for tests).
    #[cfg(test)]
    pub(super) fn tab_file(&self, ix: usize) -> Option<PathBuf> {
        match self.tabs.get(ix)? {
            None => self.file.clone(),
            Some(doc) => doc.file.clone(),
        }
    }

    /// Forget Vim history in the parked tabs.
    pub(super) fn forget_parked_vim_history(&mut self) {
        for doc in self.tabs.iter_mut().flatten() {
            doc.vim.ex_history.clear();
            doc.vim.search_history.clear();
        }
    }

    /// Leaving the active tab cancels a save prompt's review there, like
    /// Cancel, so its pending action (closing, quitting…) can't run later
    /// from a tab the user has moved away from (security review).
    fn leave_tab(&mut self) {
        if matches!(self.review.as_ref().map(review::Review::kind), Some(review::ReviewKind::BeforeSave(_))) {
            self.review = None;
        }
    }

    /// Make tab `ix` the active one.
    pub(super) fn activate_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix == self.active_tab || ix >= self.tabs.len() {
            return;
        }
        self.leave_tab();
        let Some(doc) = self.tabs[ix].take() else { return };
        let previous = self.swap_doc(doc);
        self.tabs[self.active_tab] = Some(previous);
        self.active_tab = ix;
        self.tab_became_active(window, cx);
    }

    /// Bring the window in line with the newly active document.
    fn tab_became_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = match &self.file {
            Some(f) => format!("{} — mscribe", f.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
            None => "mscribe".to_string(),
        };
        window.set_window_title(&title);
        window.set_window_edited(self.dirty);
        // Settings may have changed while this tab was in the background.
        let (numbers, wrap) = (self.settings.show_line_numbers, self.settings.wrap_lines);
        self.editor.update(cx, |e, cx| {
            e.set_line_number(numbers, window, cx);
            e.set_soft_wrap(wrap, window, cx);
        });
        self.apply_vim_mode(cx);
        self.refresh_watches();
        // It may have changed on disk while it wasn't watched.
        self.check_disk(window, cx);
        self.settings.last_file = self.file.clone();
        self.editor.update(cx, |e, cx| e.focus(window, cx));
        self.refresh_menus(cx);
        cx.notify();
    }

    /// File › New Tab (⌘T): a new, empty tab after the current one.
    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_blank_tab(window, cx);
    }

    pub(super) fn open_blank_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_tab();
        let doc = self.empty_doc(window, cx);
        let previous = self.swap_doc(doc);
        self.tabs[self.active_tab] = Some(previous);
        self.active_tab += 1;
        self.tabs.insert(self.active_tab, None);
        self.tab_became_active(window, cx);
    }

    /// Open `path` in a new tab (or the tab already showing it).
    pub(crate) fn open_in_new_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tab_with_file(&path) {
            self.activate_tab(ix, window, cx);
            return;
        }
        if !self.tab_is_blank() {
            self.open_blank_tab(window, cx);
        }
        self.load_file(path, window, cx);
    }

    /// Open `path` in a new window.
    pub(super) fn open_in_new_window(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.defer(move |cx| {
            super::windows::open_window(Some(path), false, cx);
        });
    }

    /// File › Close Tab (⌘W): close the active tab, asking about unsaved
    /// changes; the last tab closes the window.
    pub(super) fn close_tab_action(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active_tab;
        self.close_tab(ix, window, cx);
    }

    pub(super) fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_tab(ix, window, cx);
        self.confirm_discard(window, cx, |this, window, cx| this.remove_active_tab(window, cx));
    }

    /// Drop the active tab without asking.
    pub(super) fn remove_active_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() <= 1 {
            window.remove_window();
            return;
        }
        let next = if self.active_tab + 1 < self.tabs.len() { self.active_tab + 1 } else { self.active_tab - 1 };
        let Some(doc) = self.tabs[next].take() else { return };
        drop(self.swap_doc(doc));
        self.tabs.remove(self.active_tab);
        self.active_tab = if next > self.active_tab { next - 1 } else { next };
        self.tab_became_active(window, cx);
    }

    fn close_other_tabs(&mut self, keep: usize, window: &mut Window, cx: &mut Context<Self>) {
        // Close from the end, so the indices of tabs still to close stay put;
        // each one asks about unsaved changes in turn.
        let Some(ix) = (0..self.tabs.len()).rev().find(|&i| i != keep) else {
            self.activate_tab(keep.min(self.tabs.len() - 1), window, cx);
            return;
        };
        let keep = if ix < keep { keep - 1 } else { keep };
        self.activate_tab(ix, window, cx);
        self.confirm_discard(window, cx, move |this, window, cx| {
            this.remove_active_tab(window, cx);
            this.close_other_tabs(keep, window, cx);
        });
    }

    pub(super) fn show_next_tab(&mut self, _: &ShowNextTab, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        self.activate_tab((self.active_tab + 1) % n, window, cx);
    }

    pub(super) fn show_previous_tab(&mut self, _: &ShowPreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let n = self.tabs.len();
        self.activate_tab((self.active_tab + n - 1) % n, window, cx);
    }

    /// Window › Move Tab to New Window: the document, unsaved changes
    /// included, moves to a window of its own (its undo history stays
    /// behind).
    pub(super) fn move_tab_to_new_window(
        &mut self,
        _: &MoveTabToNewWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.len() <= 1 {
            return;
        }
        let file = self.file.clone();
        let text = self.dirty.then(|| self.editor.read(cx).value().to_string());
        // Open the new window and hand over unsaved text first; only then
        // let go of the tab (security review: never drop it on a failure).
        let Some((handle, view)) = super::windows::open_window(file, false, cx) else {
            self.status = Some(super::Status::error("Couldn't open a new window; the tab stays here"));
            cx.notify();
            return;
        };
        if let Some(text) = text {
            let handed_over = handle
                .update(cx, |_, new_window, cx| {
                    view.update(cx, |this, cx| this.take_unsaved_text(text, new_window, cx))
                })
                .is_ok_and(|r| r.is_ok());
            if !handed_over {
                let _ = handle.update(cx, |_, w, _| w.remove_window());
                self.status = Some(super::Status::error("Couldn't move the unsaved changes; the tab stays here"));
                cx.notify();
                return;
            }
        }
        self.dirty = false;
        self.remove_active_tab(window, cx);
    }

    /// Unsaved text handed over from another window.
    fn take_unsaved_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
        self.sync_preview(cx);
        self.update_dirty(window, cx);
    }

    fn move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.tabs.len() || to >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        // Follow the active tab (the empty slot) to its new place.
        self.active_tab = self.tabs.iter().position(Option::is_none).unwrap_or(0);
        cx.notify();
    }

    /// Ask about unsaved changes in every tab, one after another, then `then`.
    pub(super) fn confirm_discard_all(&mut self, window: &mut Window, cx: &mut Context<Self>, then: review::Then) {
        let dirty = (0..self.tabs.len()).find(|&i| match &self.tabs[i] {
            None => self.dirty,
            Some(doc) => doc.dirty,
        });
        match dirty {
            None => then(self, window, cx),
            Some(ix) => {
                self.activate_tab(ix, window, cx);
                self.confirm_discard(window, cx, move |this, window, cx| this.confirm_discard_all(window, cx, then));
            }
        }
    }

    /// The tab bar, when there's more than one tab.
    pub(super) fn render_tab_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.tabs.len() < 2 {
            return None;
        }
        let theme = cx.theme();
        let (bar_bg, active_bg, border, muted, hover) =
            (theme.title_bar, theme.background, theme.border, theme.muted_foreground, theme.secondary_hover);
        let tabs = (0..self.tabs.len()).map(|ix| {
            let (file, dirty) = match &self.tabs[ix] {
                None => (self.file.as_ref(), self.dirty),
                Some(doc) => (doc.file.as_ref(), doc.dirty),
            };
            let title: SharedString = file
                .and_then(|f| f.file_name())
                .map(|n| crate::links::display_safe(&n.to_string_lossy()))
                .unwrap_or_else(|| "Untitled".into())
                .into();
            let active = ix == self.active_tab;
            let group = SharedString::from(format!("tab-{ix}"));
            h_flex()
                .id(("tab", ix))
                .group(group.clone())
                .flex_1()
                .min_w(px(80.))
                .max_w(px(220.))
                .h(px(30.))
                .pl_3()
                .pr_1()
                .gap_1()
                .border_r_1()
                .border_color(border)
                .when(active, |d| d.bg(active_bg))
                .when(!active, |d| d.text_color(muted).hover(move |s| s.bg(hover)))
                .child(div().flex_1().min_w_0().text_sm().truncate().child(title.clone()))
                // Unsaved: a dot, which turns into the close button on hover.
                .child(
                    div()
                        .id(("tab-close", ix))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .hover(move |s| s.bg(hover))
                        .map(|d| {
                            if dirty {
                                d.child(div().size(px(7.)).rounded_full().bg(muted).group_hover(group.clone(), |s| s.invisible()))
                            } else {
                                d
                            }
                        })
                        .child(
                            div()
                                .absolute()
                                .when(!active, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                                .when(dirty, |d| d.invisible().group_hover(group.clone(), |s| s.visible()))
                                .child(Icon::new(IconName::X).size_3()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(ix, window, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.activate_tab(ix, window, cx)))
                .on_drag(DraggedTab { ix, title: title.clone() }, |tab, _, _, cx| cx.new(|_| tab.clone()))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(hover))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, _, cx| this.move_tab(dragged.ix, ix, cx)))
                .context_menu({
                    let view = cx.entity().downgrade();
                    move |menu: PopupMenu, _, _| {
                        let item = |label: &'static str, f: Box<dyn Fn(&mut MainWindow, &mut Window, &mut Context<MainWindow>)>| {
                            let view = view.clone();
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                view.update(cx, |this, cx| f(this, window, cx)).ok();
                            })
                        };
                        menu.item(item("Close Tab", Box::new(move |this, window, cx| this.close_tab(ix, window, cx))))
                            .item(item(
                                "Close Other Tabs",
                                Box::new(move |this, window, cx| this.close_other_tabs(ix, window, cx)),
                            ))
                            .separator()
                            .item(item(
                                "Move Tab to New Window",
                                Box::new(move |this, window, cx| {
                                    this.activate_tab(ix, window, cx);
                                    this.move_tab_to_new_window(&MoveTabToNewWindow, window, cx);
                                }),
                            ))
                    }
                })
        });
        Some(
            h_flex()
                .id("tab-bar")
                .w_full()
                .flex_none()
                .bg(bar_bg)
                .border_b_1()
                .border_color(border)
                .overflow_x_scroll()
                .children(tabs)
                .into_any_element(),
        )
    }
}
