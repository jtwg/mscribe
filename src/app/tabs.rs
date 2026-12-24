//! Tabs and groups: the documents in a window.
//!
//! A window shows one or more groups side by side; each group has its own
//! tabs, one of them active. Each tab is a `DocView`, a self-contained
//! document (editor, preview, find, Vim, review…). One group has the focus:
//! its active document is "the document" for menus, the title bar and the
//! status bar.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable as _, Selectable as _, h_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::MainWindow;
use super::doc::{DocEvent, DocView};
use crate::settings::{Layout, ReadingWidth};

actions!(
    mscribe,
    [
        NewTab,
        CloseTab,
        ShowNextTab,
        ShowPreviousTab,
        MoveTabToNewWindow,
        SplitRight,
        FocusLeftSide,
        FocusRightSide,
        GoBack,
        GoForward
    ]
);

use crate::session::MAX_GROUPS;

/// What to do once every document has been asked about unsaved changes.
pub(super) type WindowThen = Box<dyn FnOnce(&mut MainWindow, &mut Window, &mut Context<MainWindow>)>;

/// One group of tabs.
pub(super) struct Group {
    pub(super) tabs: Vec<Entity<DocView>>,
    pub(super) active: usize,
}

/// A tab being dragged to a new place.
#[derive(Clone)]
pub(super) struct DraggedTab {
    pub(super) group: usize,
    pub(super) ix: usize,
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

/// Continue with the window after a document has finished something (a
/// save prompt, say). Deferred: the document's update may itself be running
/// inside the window's.
fn then_in_window(
    main: WeakEntity<MainWindow>,
    window: &Window,
    cx: &mut App,
    f: impl FnOnce(&mut MainWindow, &mut Window, &mut Context<MainWindow>) + 'static,
) {
    let handle = window.window_handle();
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, cx| main.update(cx, |this, cx| f(this, window, cx)));
    });
}

impl MainWindow {
    /// The document in front: the focused group's active tab.
    pub(super) fn doc(&self) -> &Entity<DocView> {
        let group = &self.groups[self.focused_group];
        &group.tabs[group.active]
    }

    /// Every document in the window.
    pub(super) fn all_docs(&self) -> impl Iterator<Item = &Entity<DocView>> {
        self.groups.iter().flat_map(|g| g.tabs.iter())
    }

    /// Where a document is: (group, tab).
    pub(super) fn position_of(&self, doc: EntityId) -> Option<(usize, usize)> {
        self.groups
            .iter()
            .enumerate()
            .find_map(|(g, group)| group.tabs.iter().position(|d| d.entity_id() == doc).map(|t| (g, t)))
    }

    /// A new, empty document, wired to this window.
    pub(super) fn new_doc(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<DocView> {
        let shared = self.shared();
        let doc = cx.new(|cx| DocView::new(shared, window, cx));
        let sub = cx.subscribe_in(&doc, window, |this, doc, event: &DocEvent, window, cx| {
            this.on_doc_event(doc.clone(), event, window, cx)
        });
        self.doc_subscriptions.insert(doc.entity_id(), sub);
        doc
    }

    fn on_doc_event(&mut self, doc: Entity<DocView>, event: &DocEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            DocEvent::Changed => {
                if doc == *self.doc() {
                    self.update_title(window, cx);
                }
                cx.notify();
            }
            DocEvent::FileChanged => {
                let file = doc.read(cx).file.clone();
                // A file from outside the sidebar folders: keep access to it
                // after relaunching (App Sandbox). Inside them, the folder's
                // access covers it.
                if let Some(file) = &file
                    && !doc.read(cx).loading
                    && !self.folders.iter().any(|f| file.starts_with(&f.path))
                {
                    crate::access::remember(file, cx);
                }
                if doc == *self.doc() {
                    self.settings.last_file = file.clone();
                    self.save_settings(cx);
                    self.update_title(window, cx);
                }
                self.refresh_watches(cx);
                // A new file may belong in a sidebar folder.
                if let Some(file) = file {
                    for ix in 0..self.folders.len() {
                        if file.starts_with(&self.folders[ix].path) && self.folders[ix].tree.is_some() {
                            self.rescan(ix, cx);
                        }
                    }
                }
                cx.notify();
            }
            DocEvent::Open { path, anchor } => {
                // A link: open it in this document's group.
                if let Some((g, _)) = self.position_of(doc.entity_id()) {
                    self.focused_group = g;
                }
                self.open_path_at(path.clone(), anchor.clone(), window, cx);
            }
            DocEvent::Close => self.remove_doc(doc.entity_id(), window, cx),
            // A file from last time that's gone: its tab goes, unless it's the
            // window's last, which stays as an empty document.
            DocEvent::Gone => {
                if self.all_docs().count() > 1 {
                    self.remove_doc(doc.entity_id(), window, cx);
                } else {
                    doc.update(cx, |d, cx| d.clear_document(window, cx));
                }
            }
            DocEvent::FocusSide(side) => self.focus_side(*side, window, cx),
            DocEvent::SplitRight => self.split_right(&SplitRight, window, cx),
            DocEvent::ViewChanged => {
                // New documents open the way this one was last shown.
                let (layout, width) = (doc.read(cx).settings.layout, doc.read(cx).settings.width);
                self.settings.layout = layout;
                self.settings.width = width;
                self.save_settings(cx);
                self.refresh_menus(cx);
                cx.notify();
            }
        }
    }

    /// The window title and the unsaved-changes dot follow the document in
    /// front.
    pub(super) fn update_title(&self, window: &mut Window, cx: &App) {
        let doc = self.doc().read(cx);
        let title = match &doc.file {
            Some(_) => format!("{} — mscribe", doc.title()),
            None => "mscribe".into(),
        };
        window.set_window_title(&crate::links::display_safe(&title));
        window.set_window_edited(doc.dirty);
    }

    /// Whether any document has unsaved changes.
    pub(super) fn any_dirty(&self, cx: &App) -> bool {
        self.all_docs().any(|d| d.read(cx).dirty)
    }

    /// A document with unsaved changes not yet asked about ("Don't Save"
    /// not chosen for it in what's under way).
    pub(super) fn unasked(&self, cx: &App) -> Option<Entity<DocView>> {
        self.all_docs().find(|d| d.read(cx).dirty && !d.read(cx).discard_chosen).cloned()
    }

    /// Start asking afresh: "Don't Save" answers from a quit, reset or
    /// close that was cancelled no longer count.
    pub(super) fn forget_discard_choices(&self, cx: &mut App) {
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            doc.update(cx, |d, _| d.discard_chosen = false);
        }
    }

    /// The tab showing `path`: in the focused group first, then any group.
    pub(super) fn go_back(&mut self, _: &GoBack, window: &mut Window, cx: &mut Context<Self>) {
        self.go(true, window, cx);
    }

    pub(super) fn go_forward(&mut self, _: &GoForward, window: &mut Window, cx: &mut Context<Self>) {
        self.go(false, window, cx);
    }

    /// Back or Forward in the tab in front. A document open in another tab
    /// is shown there (one file never has two editors); else this tab shows
    /// it, after asking about unsaved changes.
    fn go(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc().clone();
        let Some(target) = doc.read(cx).history_target(back).cloned() else { return };
        if let Some((g, t)) = self.tab_with_file(&target.file, cx)
            && self.groups[g].tabs[t] != doc
        {
            doc.update(cx, |d, _| {
                if back { d.back.pop() } else { d.forward.pop() };
            });
            self.activate(g, t, window, cx);
            let other = self.doc().clone();
            other.update(cx, |d, cx| d.scroll_to_line(target.line, 30, window, cx));
            return;
        }
        // Within the document: nothing to ask about.
        if doc.read(cx).file.as_ref() == Some(&target.file) {
            doc.update(cx, |d, cx| d.go(back, window, cx));
            return;
        }
        doc.update(cx, |d, cx| d.confirm_discard(window, cx, move |d, window, cx| d.go(back, window, cx)));
    }

    pub(super) fn tab_with_file(&self, path: &Path, cx: &App) -> Option<(usize, usize)> {
        let in_group = |g: usize| {
            self.groups[g].tabs.iter().position(|d| d.read(cx).file.as_deref() == Some(path)).map(|t| (g, t))
        };
        in_group(self.focused_group).or_else(|| (0..self.groups.len()).find_map(in_group))
    }

    /// Bring a tab to the front and focus its group.
    pub(super) fn activate(&mut self, group: usize, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        if group >= self.groups.len() || tab >= self.groups[group].tabs.len() {
            return;
        }
        if (group, tab) != (self.focused_group, self.groups[self.focused_group].active) {
            // Leaving a document cancels a save prompt's review there, so its
            // pending action can't run later from elsewhere (security review).
            self.doc().update(cx, |d, cx| d.cancel_save_review(cx));
        }
        self.groups[group].active = tab;
        self.focused_group = group;
        let doc = self.doc().clone();
        // It may have changed on disk while it was in the background.
        doc.update(cx, |d, cx| {
            d.check_disk(window, cx);
            d.focus(window, cx);
        });
        self.settings.last_file = doc.read(cx).file.clone();
        self.update_title(window, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Move to another side of a split window (⌥⌘← ⌥⌘→, Vim's Ctrl-W).
    pub(super) fn focus_side(&mut self, side: crate::vim::Side, window: &mut Window, cx: &mut Context<Self>) {
        use crate::vim::Side;
        let (g, n) = (self.focused_group, self.groups.len());
        let to = match side {
            Side::Left => g.saturating_sub(1),
            Side::Right => (g + 1).min(n - 1),
            Side::Other => (g + 1) % n,
        };
        self.focus_group(to, window, cx);
    }

    pub(super) fn focus_left_side(&mut self, _: &FocusLeftSide, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_side(crate::vim::Side::Left, window, cx);
    }

    pub(super) fn focus_right_side(&mut self, _: &FocusRightSide, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_side(crate::vim::Side::Right, window, cx);
    }

    /// Focus a group (clicked into), without changing its tab.
    pub(super) fn focus_group(&mut self, group: usize, window: &mut Window, cx: &mut Context<Self>) {
        if group != self.focused_group && group < self.groups.len() {
            let tab = self.groups[group].active;
            self.activate(group, tab, window, cx);
        }
    }

    /// Open `path` in the focused group: in the tab already showing it, else
    /// in the current tab, or in a new tab if the current one has unsaved
    /// changes.
    pub(crate) fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_path_at(path, None, window, cx);
    }

    /// As `open_path`, then go to heading `anchor`.
    pub(super) fn open_path_at(
        &mut self,
        path: PathBuf,
        anchor: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((g, t)) = self.tab_with_file(&path, cx) {
            self.activate(g, t, window, cx);
            if let Some(anchor) = anchor {
                self.doc().clone().update(cx, |d, cx| d.jump_to_anchor(&anchor, window, cx));
            }
            return;
        }
        if self.doc().read(cx).dirty {
            self.open_blank_tab(window, cx);
        }
        let doc = self.doc().clone();
        doc.update(cx, |d, cx| d.open(path, anchor, window, cx));
    }

    /// Open `path` in a new tab of the focused group (or the tab already
    /// showing it).
    pub(crate) fn open_in_new_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((g, t)) = self.tab_with_file(&path, cx) {
            self.activate(g, t, window, cx);
            return;
        }
        if !self.doc().read(cx).is_blank() {
            self.open_blank_tab(window, cx);
        }
        let doc = self.doc().clone();
        doc.update(cx, |d, cx| d.open(path, None, window, cx));
    }

    /// Open `path` in a new window.
    pub(super) fn open_in_new_window(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.defer(move |cx| {
            super::windows::open_window(Some(path), false, cx);
        });
    }

    /// File › New Tab (⌘T): a new, empty tab after the current one.
    pub(super) fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.open_blank_tab(window, cx);
    }

    pub(super) fn open_blank_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.new_doc(window, cx);
        let g = self.focused_group;
        let at = self.groups[g].active + 1;
        self.groups[g].tabs.insert(at, doc);
        self.activate(g, at, window, cx);
    }

    /// File › Close Tab (⌘W): close the document in front, asking about
    /// unsaved changes; the window's last tab empties instead (see
    /// `remove_doc`).
    pub(super) fn close_tab_action(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc().clone();
        doc.update(cx, |d, cx| d.request_close(window, cx));
    }

    /// Close a tab, asking about unsaved changes.
    pub(super) fn close_tab(&mut self, group: usize, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(group, tab, window, cx);
        let doc = self.doc().clone();
        doc.update(cx, |d, cx| d.request_close(window, cx));
    }

    /// Drop a document's tab without asking. An empty group goes away. The
    /// window's last tab stays, emptied back to the start screen; closing
    /// it when it's already empty (or untitled, its text not to be saved)
    /// closes the window.
    pub(super) fn remove_doc(&mut self, doc: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((g, t)) = self.position_of(doc) else { return };
        if self.groups.len() == 1 && self.groups[0].tabs.len() == 1 {
            let last = self.groups[0].tabs[0].clone();
            let d = last.read(cx);
            if d.is_blank() || d.file.is_none() && d.discard_chosen {
                window.remove_window();
            } else {
                // The focus leaves the editor, now off screen, for the start
                // screen: its buttons send their commands from there.
                last.update(cx, |d, cx| {
                    d.clear_document(window, cx);
                    d.focus(window, cx);
                });
                self.update_title(window, cx);
                self.refresh_menus(cx);
                self.refresh_watches(cx);
            }
            return;
        }
        self.groups[g].tabs.remove(t);
        // Its events no longer concern the window.
        self.doc_subscriptions.remove(&doc);
        if self.groups[g].tabs.is_empty() {
            self.groups.remove(g);
            if self.focused_group >= self.groups.len() || (self.focused_group > g) {
                self.focused_group = self.focused_group.saturating_sub(1);
            }
        } else if self.groups[g].active >= self.groups[g].tabs.len() || (self.groups[g].active > t) {
            self.groups[g].active = self.groups[g].active.saturating_sub(1);
        }
        let g = self.focused_group.min(self.groups.len() - 1);
        let t = self.groups[g].active;
        self.focused_group = g;
        // Activate without the "leaving" step: the document left is gone.
        self.groups[g].active = t;
        let front = self.doc().clone();
        front.update(cx, |d, cx| {
            d.check_disk(window, cx);
            d.focus(window, cx);
        });
        self.settings.last_file = front.read(cx).file.clone();
        self.update_title(window, cx);
        self.refresh_menus(cx);
        self.refresh_watches(cx);
        cx.notify();
    }

    /// Close every tab of `keep`'s group but `keep`, one at a time, each
    /// asking about unsaved changes in turn; Cancel stops.
    fn close_other_tabs(&mut self, keep: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((g, _)) = self.position_of(keep) else { return };
        let Some(next) = self.groups[g].tabs.iter().rev().find(|d| d.entity_id() != keep).cloned() else {
            if let Some((g, t)) = self.position_of(keep) {
                self.activate(g, t, window, cx);
            }
            return;
        };
        if let Some((ng, nt)) = self.position_of(next.entity_id()) {
            self.activate(ng, nt, window, cx);
        }
        let main = cx.entity().downgrade();
        let next_id = next.entity_id();
        next.update(cx, |d, cx| {
            d.confirm_discard(window, cx, move |_, window, cx| {
                then_in_window(main, window, cx, move |this, window, cx| {
                    this.remove_doc(next_id, window, cx);
                    this.close_other_tabs(keep, window, cx);
                });
            })
        });
    }

    pub(super) fn show_next_tab(&mut self, _: &ShowNextTab, window: &mut Window, cx: &mut Context<Self>) {
        let g = self.focused_group;
        let n = self.groups[g].tabs.len();
        self.activate(g, (self.groups[g].active + 1) % n, window, cx);
    }

    pub(super) fn show_previous_tab(&mut self, _: &ShowPreviousTab, window: &mut Window, cx: &mut Context<Self>) {
        let g = self.focused_group;
        let n = self.groups[g].tabs.len();
        self.activate(g, (self.groups[g].active + n - 1) % n, window, cx);
    }

    /// Window › Move Tab to New Window: the document, unsaved changes
    /// included, moves to a window of its own (its undo history stays
    /// behind). The new window is opened and given the text first; only then
    /// does the tab go (security review).
    pub(super) fn move_tab_to_new_window(
        &mut self,
        _: &MoveTabToNewWindow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.all_docs().count() <= 1 {
            return;
        }
        let doc = self.doc().clone();
        let (file, text) = {
            let d = doc.read(cx);
            (d.file.clone(), d.dirty.then(|| d.editor.read(cx).value().to_string()))
        };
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
        doc.update(cx, |d, _| d.dirty = false);
        self.remove_doc(doc.entity_id(), window, cx);
    }

    /// Unsaved text handed over from another window.
    pub(super) fn take_unsaved_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc().clone();
        doc.update(cx, |d, cx| {
            d.editor.update(cx, |e, cx| e.set_value(text, window, cx));
            d.sync_preview(cx);
            d.update_dirty(window, cx);
        });
    }

    /// Move a tab within or between groups (to just before `to`'s tab, or the
    /// end of the group when `to.1` is past it).
    pub(super) fn move_tab(
        &mut self,
        from: (usize, usize),
        to: (usize, usize),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if from == to || from.0 >= self.groups.len() || to.0 >= self.groups.len() {
            return;
        }
        if from.1 >= self.groups[from.0].tabs.len() {
            return;
        }
        let doc = self.groups[from.0].tabs.remove(from.1);
        let id = doc.entity_id();
        let to_ix = to.1.min(self.groups[to.0].tabs.len());
        self.groups[to.0].tabs.insert(to_ix, doc);
        if self.groups[from.0].tabs.is_empty() {
            self.groups.remove(from.0);
            self.focused_group = 0;
        } else {
            let n = self.groups[from.0].tabs.len();
            self.groups[from.0].active = self.groups[from.0].active.min(n - 1);
        }
        if let Some((g, t)) = self.position_of(id) {
            // `activate` would cancel a review in the moved document itself.
            self.focused_group = g;
            self.groups[g].active = t;
            // The keyboard follows the moved document.
            let front = self.doc().clone();
            front.update(cx, |d, cx| d.focus(window, cx));
            self.update_title(window, cx);
            self.refresh_menus(cx);
            cx.notify();
        }
    }

    /// Ask about unsaved changes in every document, one after another, then
    /// `then`; Cancel stops.
    pub(super) fn confirm_discard_all(&mut self, window: &mut Window, cx: &mut Context<Self>, then: WindowThen) {
        self.forget_discard_choices(cx);
        self.confirm_discard_rest(window, cx, then);
    }

    /// As `confirm_discard_all`, for the documents not asked about yet.
    pub(super) fn confirm_discard_rest(&mut self, window: &mut Window, cx: &mut Context<Self>, then: WindowThen) {
        let Some(doc) = self.unasked(cx) else {
            then(self, window, cx);
            return;
        };
        if let Some((g, t)) = self.position_of(doc.entity_id()) {
            self.activate(g, t, window, cx);
        }
        let main = cx.entity().downgrade();
        doc.update(cx, |d, cx| {
            d.confirm_discard(window, cx, move |_, window, cx| {
                then_in_window(main, window, cx, move |this, window, cx| this.confirm_discard_rest(window, cx, then));
            })
        });
    }

    /// View › Split Right (⌘\\): with one group, the current tab moves into
    /// a new group on the right (or, if it's the only tab, the new group
    /// starts empty); with two, they join back into one.
    pub(super) fn split_right(&mut self, _: &SplitRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.groups.len() >= MAX_GROUPS {
            self.join_groups(window, cx);
            return;
        }
        let g = self.focused_group;
        if self.groups[g].tabs.len() > 1 {
            let t = self.groups[g].active;
            let doc = self.groups[g].tabs.remove(t);
            self.groups[g].active = self.groups[g].active.min(self.groups[g].tabs.len() - 1);
            self.groups.insert(g + 1, Group { tabs: vec![doc], active: 0 });
        } else {
            let doc = self.new_doc(window, cx);
            self.groups.insert(g + 1, Group { tabs: vec![doc], active: 0 });
        }
        // Don't cancel anything in the moved document: just focus it.
        self.focused_group = g + 1;
        let front = self.doc().clone();
        front.update(cx, |d, cx| d.focus(window, cx));
        self.update_title(window, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Put every group's tabs back into one group, in order. Empty, unchanged
    /// documents from the second group are dropped.
    fn join_groups(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.groups.len() < 2 {
            return;
        }
        let front = self.doc().entity_id();
        let rest: Vec<Group> = self.groups.drain(1..).collect();
        for group in rest {
            for doc in group.tabs {
                if doc.read(cx).is_blank() && doc.entity_id() != front {
                    self.doc_subscriptions.remove(&doc.entity_id());
                    continue;
                }
                self.groups[0].tabs.push(doc);
            }
        }
        let t = self.groups[0].tabs.iter().position(|d| d.entity_id() == front).unwrap_or(0);
        self.focused_group = 0;
        self.groups[0].active = t;
        self.update_title(window, cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Open `path` in the other group (creating it if there's only one), so
    /// it's side by side with the document in front.
    pub(super) fn open_to_the_side(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((g, t)) = self.tab_with_file(&path, cx) {
            if g != self.focused_group {
                // Already on the other side.
                self.activate(g, t, window, cx);
                return;
            }
            // On this side: move its tab across (a group's only tab moves
            // into a new group; the side it leaves closes if it empties).
            if self.groups.len() < MAX_GROUPS {
                if self.groups[g].tabs.len() > 1 {
                    let doc = self.groups[g].tabs.remove(t);
                    self.groups[g].active = self.groups[g].active.min(self.groups[g].tabs.len() - 1);
                    self.groups.insert(g + 1, Group { tabs: vec![doc], active: 0 });
                    self.focused_group = g + 1;
                    // The keyboard follows, as with Split Right.
                    let front = self.doc().clone();
                    front.update(cx, |d, cx| d.focus(window, cx));
                    self.update_title(window, cx);
                    self.refresh_menus(cx);
                    cx.notify();
                }
            } else {
                let other = if g == 0 { 1 } else { 0 };
                let end = self.groups[other].tabs.len();
                self.move_tab((g, t), (other, end), window, cx);
            }
            return;
        }
        let other = if self.groups.len() < MAX_GROUPS {
            let doc = self.new_doc(window, cx);
            let at = self.focused_group + 1;
            self.groups.insert(at, Group { tabs: vec![doc], active: 0 });
            at
        } else if self.focused_group == 0 {
            1
        } else {
            0
        };
        let tab = self.groups[other].active;
        self.activate(other, tab, window, cx);
        self.open_in_new_tab(path, window, cx);
    }

    /// The view controls for group `g`'s document: Edit / Split / Read and,
    /// in Read, the reading width, as compact icons. Other text (and an
    /// empty document) has no preview: the buttons stay, disabled, so the
    /// bar doesn't change shape between tabs.
    fn render_view_controls(&self, g: usize, cx: &mut Context<Self>) -> AnyElement {
        let doc = self.groups[g].tabs[self.groups[g].active].read(cx);
        let markdown = !doc.plain_text && !doc.is_blank();
        let (layout, width) = (doc.settings.layout, doc.settings.width);
        let id = |name: &str| SharedString::from(format!("{name}-{g}"));
        let view_button = |name: &str, icon: IconName, tip: &'static str, this_layout: Layout| {
            Button::new(id(name))
                .icon(icon)
                .xsmall()
                .ghost()
                .disabled(!markdown)
                .selected(markdown && layout == this_layout)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_group(g, window, cx);
                    let doc = this.doc().clone();
                    doc.update(cx, |d, cx| d.set_layout(this_layout, cx));
                }))
        };
        // Reading width applies wherever the preview shows (Read and Split):
        // in Edit the buttons stay, disabled, as the menu's items do, so the
        // bar keeps its shape.
        let reading = markdown && layout != Layout::Edit;
        let width_button = |name: &str, icon: IconName, tip: &'static str, this_width: ReadingWidth| {
            Button::new(id(name))
                .icon(icon)
                .xsmall()
                .ghost()
                .disabled(!reading)
                .selected(reading && width == this_width)
                .tooltip(tip)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus_group(g, window, cx);
                    let doc = this.doc().clone();
                    doc.update(cx, |d, cx| d.set_width(this_width, cx));
                }))
        };
        let (can_back, can_forward) = (!doc.back.is_empty(), !doc.forward.is_empty());
        let go_button = |name: &str, icon: IconName, tip: &'static str, back: bool, enabled: bool| {
            Button::new(id(name)).icon(icon).xsmall().ghost().disabled(!enabled).tooltip(tip).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.focus_group(g, window, cx);
                    this.go(back, window, cx);
                },
            ))
        };
        h_flex()
            .flex_none()
            .gap_0p5()
            .px_1()
            .child(go_button("go-back", IconName::ChevronLeft, "Back (\u{2303}\u{2318}\u{2190})", true, can_back))
            .child(go_button("go-forward", IconName::ChevronRight, "Forward (\u{2303}\u{2318}\u{2192})", false, can_forward))
            .child(div().w(px(1.)).h(px(16.)).mx_1().bg(cx.theme().border))
            .child(width_button("width-readable", IconName::FoldHorizontal, "Readable Width", ReadingWidth::Readable))
            .child(width_button("width-wide", IconName::UnfoldHorizontal, "Wide", ReadingWidth::Wide))
            .child(width_button("width-full", IconName::MoveHorizontal, "Full Width", ReadingWidth::Full))
            .child(div().w(px(1.)).h(px(16.)).mx_1().bg(cx.theme().border))
            .child(view_button("view-edit", IconName::SquarePen, "Edit (⌘1 or ⌥⌘1)", Layout::Edit))
            .child(view_button(
                "view-split",
                IconName::Columns2,
                "Split: Source and Preview (⌘2 or ⌥⌘2)",
                Layout::Split,
            ))
            .child(view_button("view-read", IconName::BookOpen, "Read (⌘3 or ⌥⌘3)", Layout::Read))
            .into_any_element()
    }

    /// A tab's right-click menu. What doesn't apply to its document (a
    /// path, for one never saved; the sidebar, for one outside its folders)
    /// stays listed but disabled.
    fn tab_menu(&self, doc_id: EntityId, menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some((g, ix)) = self.position_of(doc_id) else { return menu };
        let file = self.groups[g].tabs[ix].read(cx).file.clone();
        let (full, relative) = file.as_deref().map(|f| self.paths_to_copy(f)).unwrap_or_default();
        let listed = file.clone().filter(|f| self.in_sidebar_folder(f));
        let view = self.weak_self.clone();
        let item = |label: &'static str, f: Box<dyn Fn(&mut MainWindow, &mut Window, &mut Context<MainWindow>)>| {
            let view = view.clone();
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                view.update(cx, |this, cx| f(this, window, cx)).ok();
            })
        };
        let copy = |label: &'static str, text: Option<String>| {
            PopupMenuItem::new(label).disabled(text.is_none()).on_click(move |_, _, cx| {
                if let Some(text) = &text {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                }
            })
        };
        // The tabs may change while the menu is open: each looks its tab up
        // when chosen.
        menu.item(item(
            "Close Tab",
            Box::new(move |this, window, cx| {
                if let Some((g, ix)) = this.position_of(doc_id) {
                    this.close_tab(g, ix, window, cx);
                }
            }),
        ))
            .item(item(
                "Close Other Tabs",
                Box::new(move |this, window, cx| this.close_other_tabs(doc_id, window, cx)),
            ))
            .separator()
            .item(item(
                "Move Tab to New Window",
                Box::new(move |this, window, cx| {
                    if let Some((g, ix)) = this.position_of(doc_id) {
                        this.activate(g, ix, window, cx);
                        this.move_tab_to_new_window(&MoveTabToNewWindow, window, cx);
                    }
                }),
            ))
            .separator()
            .item(copy("Copy Path", full))
            .item(copy("Copy Relative Path", relative))
            .separator()
            .item(PopupMenuItem::new("Show in Finder").disabled(file.is_none()).on_click(move |_, _, cx| {
                if let Some(file) = &file {
                    cx.reveal_path(file);
                }
            }))
            .item(
                item("Show in Sidebar", {
                    let listed = listed.clone();
                    Box::new(move |this, window, cx| {
                        if let Some(file) = &listed {
                            this.show_tab_in_sidebar(doc_id, file.clone(), window, cx);
                        }
                    })
                })
                .disabled(listed.is_none()),
            )
    }

    /// Bring a tab to the front (the sidebar highlights the document in
    /// front) and show its file in the sidebar.
    pub(super) fn show_tab_in_sidebar(
        &mut self,
        doc_id: EntityId,
        file: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((g, ix)) = self.position_of(doc_id) {
            self.activate(g, ix, window, cx);
        }
        self.show_in_sidebar(file, cx);
    }

    /// The tab bar of group `g`, with the view controls of its active
    /// document on the right. A lone document has its tab too, so the bar
    /// doesn't change shape as tabs come and go.
    pub(super) fn render_tab_bar(&self, g: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (bar_bg, active_bg, border, muted, hover) =
            (theme.title_bar, theme.background, theme.border, theme.muted_foreground, theme.secondary_hover);
        let group = &self.groups[g];
        let focused = g == self.focused_group;
        let mut tabs = Vec::new();
        for (ix, doc) in group.tabs.iter().enumerate() {
            let (title, dirty) = {
                let d = doc.read(cx);
                (SharedString::from(crate::links::display_safe(&d.title())), d.dirty)
            };
            let active = ix == group.active;
            let hover_group = SharedString::from(format!("tab-{g}-{ix}"));
            let doc_id = doc.entity_id();
            let tab = h_flex()
                .id(("tab", g * 10_000 + ix))
                .group(hover_group.clone())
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
                .when(active && !focused, |d| d.text_color(muted))
                .when(!active, |d| d.text_color(muted).hover(move |s| s.bg(hover)))
                .child(div().flex_1().min_w_0().text_sm().truncate().child(title.clone()))
                // Unsaved: a dot, which turns into the close button on hover.
                .child(
                    div()
                        .id(("tab-close", g * 10_000 + ix))
                        .size(px(18.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .hover(move |s| s.bg(hover))
                        .when(dirty, |d| {
                            d.child(
                                div()
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(muted)
                                    .group_hover(hover_group.clone(), |s| s.invisible()),
                            )
                        })
                        .child(
                            div()
                                .absolute()
                                .when(!active, |d| d.invisible().group_hover(hover_group.clone(), |s| s.visible()))
                                .when(dirty, |d| d.invisible().group_hover(hover_group.clone(), |s| s.visible()))
                                .child(Icon::new(IconName::X).size_3()),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.close_tab(g, ix, window, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.activate(g, ix, window, cx)))
                .on_drag(DraggedTab { group: g, ix, title: title.clone() }, |tab, _, _, cx| cx.new(|_| tab.clone()))
                .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(hover))
                .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                    this.move_tab((dragged.group, dragged.ix), (g, ix), window, cx)
                }))
                .context_menu({
                    let view = cx.entity().downgrade();
                    move |menu, _, cx| match view.upgrade() {
                        Some(view) => view.read(cx).tab_menu(doc_id, menu, cx),
                        None => menu,
                    }
                });
            tabs.push(tab);
        }
        let n_tabs = group.tabs.len();
        h_flex()
            .id(("tab-bar", g))
            .w_full()
            .flex_none()
            .h(px(31.))
            .bg(bar_bg)
            .border_b_1()
            .border_color(border)
            // With the sidebar hidden, its button is at the left of the first bar.
            .when(g == 0 && !self.settings.sidebar_visible, |d| {
                d.child(div().px_2().flex_none().child(self.render_sidebar_button(cx)))
            })
            .child(
                h_flex()
                    .id(("tab-strip", g))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_x_scroll()
                    .children(tabs)
                    // Dropping on the empty end of the strip moves a tab to the
                    // end of this group.
                    .child(
                        div()
                            .id(("tab-strip-end", g))
                            .flex_1()
                            .h_full()
                            .drag_over::<DraggedTab>(move |s, _, _, _| s.bg(hover))
                            .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                                this.move_tab((dragged.group, dragged.ix), (g, n_tabs), window, cx)
                            })),
                    ),
            )
            .child(self.render_view_controls(g, cx))
            .into_any_element()
    }
}
