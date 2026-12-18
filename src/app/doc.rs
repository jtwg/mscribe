//! One document: its editor, preview, find, review, scroll sync and Vim
//! state, rendered as a self-contained view. A window holds any number of
//! them, in tabs and side-by-side groups.
//!
//! A document keeps a copy of the window's settings (its own Edit / Split /
//! Read view and reading width, the rest shared), the sidebar folders (for
//! images and where to save), and the fonts in use; the window updates them.
//! It tells the window what concerns it through `DocEvent`s.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Paste, RangeDecorationCollection, Redo, Undo};
use gpui_kit::component::text::{TableData, TextView, TextViewState, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_resizable, resizable_panel};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    DiskNotice, OpenFile, Save, ShowEdit, ShowRead, ShowSplit, Status, WidthFull, WidthReadable, WidthWide,
    file_language, find, review, scroll_sync,
};
use crate::disk::{self, BeforeSave, DiskAction, OnDisk};
use crate::fonts;
use crate::library;
use crate::links::{self, FileRisk, LinkTarget};
use crate::settings::{Layout, ReadingWidth, Settings};
use crate::watcher::Change;

/// What a document tells its window.
pub(super) enum DocEvent {
    /// Its title, unsaved state or status changed: redraw, retitle.
    Changed,
    /// A file was opened in it, or it was saved to a new place: remember it,
    /// watch it, and rescan the sidebar folder it's in.
    FileChanged,
    /// Open another file, from a link (with a heading to jump to).
    Open { path: PathBuf, anchor: Option<String> },
    /// Close this document's tab (it has already asked about unsaved
    /// changes).
    Close,
    /// Its view (Edit, Split, Read) or reading width changed: the window
    /// remembers it for new documents.
    ViewChanged,
    /// The file it was opening (from the last session) no longer exists.
    Gone,
    /// Vim's Ctrl-W: move to another side of the split window.
    FocusSide(crate::vim::Side),
    /// Vim's Ctrl-W v: split the window.
    SplitRight,
}

pub(super) struct DocView {
    pub(super) file: Option<PathBuf>,
    /// Whether the editor's text differs from the file on disk.
    pub(super) dirty: bool,
    /// "Don't Save" was chosen for it in the quit, reset or window close
    /// under way: that goes on to the next document, but the changes are
    /// kept, still unsaved, in case it's cancelled (security review).
    pub(super) discard_chosen: bool,
    /// The file's text as last loaded or saved; `None` when it isn't on disk
    /// (a new document, or one deleted by another app).
    pub(super) disk_text: Option<String>,
    /// A change made by another app that needs a decision.
    pub(super) disk_notice: Option<DiskNotice>,
    /// The user chose to replace what's on disk, whatever it is (the save
    /// panel's Replace, Keep My Version on a file that can't be read). Good
    /// for the next save only, and dropped when the file changes again.
    pub(super) replace_chosen: disk::Replace,
    /// A save is checking and writing the file in the background.
    pub(super) saving: bool,
    /// Saves asked for while one was under way, run when it ends: what
    /// each runs after saving.
    queued_saves: Vec<Option<AfterSave>>,
    /// Counts saves, so one that ends after the document changed (closed,
    /// another file opened) is ignored.
    save_id: u64,
    /// Counts the background reads of the file, so a read started before a
    /// save or another check is never acted on after it.
    disk_check: u64,
    pub(super) editor: Entity<EditorState>,
    /// The rendered preview, kept in step with the editor.
    pub(super) preview: Entity<TextViewState>,
    pub(super) preview_scroll: ScrollHandle,
    /// A heading to jump to once the file being opened has loaded.
    pub(super) pending_anchor: Option<String>,
    /// The open file isn't Markdown: shown in the editor only.
    pub(super) plain_text: bool,
    /// Its file is being read in the background.
    pub(super) loading: bool,
    pub(super) vim: super::vim_adapter::VimDoc,
    /// The documents this tab showed before (most recent last), and those
    /// it went back from: Go → Back and Forward.
    pub(super) back: Vec<super::history::Place>,
    pub(super) forward: Vec<super::history::Place>,
    /// Where Back or Forward is taking a document being opened.
    pub(super) pending_line: Option<f32>,
    /// Whether the file is a help page, kept for the file it was worked out
    /// for (it's asked on every key and redraw; working it out reads disk).
    pub(super) help_page: std::cell::RefCell<Option<(PathBuf, bool)>>,
    /// The editor takes no typing (Vim has it, or it's a help page): given
    /// to the editor each time it's drawn, which would otherwise make it
    /// editable again (see `apply_vim_mode`).
    pub(super) editor_readonly: bool,
    /// Vim's cursor in Visual modes, where the editor's caret sits at the
    /// selection edge instead.
    pub(super) vim_head: usize,
    pub(super) vim_message: Option<SharedString>,
    pub(super) block_cursor: Option<RangeDecorationCollection>,
    pub(super) block_cursor_at: Option<std::ops::Range<usize>>,
    /// The Visual block ranges drawn, and the decorations drawing them.
    pub(super) block_drawn: Vec<std::ops::Range<usize>>,
    pub(super) visual_block: Option<gpui_kit::component::input::TextDecorationCollection>,
    /// Find: the bar, the query and its matches in this document.
    pub(super) find: find::FindState,
    /// Split view's scroll sync.
    pub(super) scroll_sync: scroll_sync::ScrollSync,
    /// The review-changes panel, when open.
    pub(super) review: Option<review::Review>,
    /// Vim's reading keys in the preview: a half-typed command.
    pub(super) reader: super::reader::Reader,
    /// A short message about this document for the status bar.
    pub(super) status: Option<Status>,
    /// The window's settings; `layout` and `width` are this document's own.
    pub(super) settings: Settings,
    /// The sidebar folders: images may come from them, and new documents
    /// are saved in the first.
    pub(super) folder_paths: Vec<PathBuf>,
    /// The resolved fonts in use.
    pub(super) reading_family: SharedString,
    pub(super) mono_family: SharedString,
    pub(super) focus_handle: FocusHandle,
    pub(super) subscriptions: Vec<Subscription>,
}

impl EventEmitter<DocEvent> for DocView {}

impl Focusable for DocView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// What a document needs from its window.
#[derive(Clone)]
pub(super) struct Shared {
    pub settings: Settings,
    pub folder_paths: Vec<PathBuf>,
    pub reading_family: SharedString,
    pub mono_family: SharedString,
}

/// What to run after a save succeeds.
type AfterSave = Box<dyn FnOnce(&mut DocView, &mut Window, &mut Context<DocView>)>;

impl DocView {
    /// A new, empty document, in the window's default view.
    pub(super) fn new(shared: Shared, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = shared.settings;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                // Plain text until it has a name (see `set_kind`).
                .language("text")
                .soft_wrap(settings.wrap_lines)
                .line_number(settings.show_line_numbers)
        });
        let preview = cx.new(|cx| TextViewState::markdown("", cx));
        let subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.sync_text_changed();
                    this.sync_preview(cx);
                    this.update_dirty(window, cx);
                }
            }),
            // Keyboard scrolling in the editor (paging, moving the cursor).
            cx.observe_in(&editor, window, |this, _, window, cx| this.editor_maybe_scrolled(window, cx)),
            // Mouse clicks and other editor-side moves: keep Vim's block
            // cursor in step.
            cx.observe(&editor, |this, _, cx| this.sync_vim_cursor(cx)),
        ];
        let mut this = Self {
            file: None,
            dirty: false,
            discard_chosen: false,
            disk_text: None,
            disk_notice: None,
            replace_chosen: disk::Replace::Nothing,
            saving: false,
            queued_saves: Vec::new(),
            save_id: 0,
            disk_check: 0,
            editor,
            preview,
            preview_scroll: ScrollHandle::new(),
            pending_anchor: None,
            plain_text: true,
            loading: false,
            vim: Default::default(),
            back: Vec::new(),
            forward: Vec::new(),
            pending_line: None,
            help_page: Default::default(),
            editor_readonly: false,
            vim_head: 0,
            vim_message: None,
            block_cursor: None,
            block_cursor_at: None,
            block_drawn: Vec::new(),
            visual_block: None,
            find: find::FindState::default(),
            scroll_sync: scroll_sync::ScrollSync::default(),
            review: None,
            reader: Default::default(),
            status: None,
            settings,
            folder_paths: shared.folder_paths,
            reading_family: shared.reading_family,
            mono_family: shared.mono_family,
            focus_handle: cx.focus_handle(),
            subscriptions,
        };
        this.install_vim(window, cx);
        this
    }

    /// The window's settings, folders or fonts changed. This document keeps
    /// its own view and reading width.
    pub(super) fn set_shared(&mut self, shared: Shared, window: &mut Window, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.settings, shared.settings);
        self.settings.layout = old.layout;
        self.settings.width = old.width;
        self.folder_paths = shared.folder_paths;
        self.reading_family = shared.reading_family;
        self.mono_family = shared.mono_family;
        let (numbers, wrap) = (self.settings.show_line_numbers, self.settings.wrap_lines);
        self.editor.update(cx, |e, cx| {
            e.set_line_number(numbers, window, cx);
            e.set_soft_wrap(wrap, window, cx);
        });
        if old.vim_enabled != self.settings.vim_enabled {
            self.reset_vim(cx);
        }
        if old.remember_vim_history && !self.settings.remember_vim_history {
            self.forget_vim_history(cx);
        }
        cx.notify();
    }

    /// The document's title: its file name, or "Untitled".
    pub(super) fn title(&self) -> String {
        self.file
            .as_ref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// Take the keyboard focus: the editor when it's on screen, otherwise
    /// the document itself (in the Read view, say).
    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let editor_shown = self.plain_text || self.settings.layout != Layout::Read;
        if editor_shown && !self.is_blank() {
            self.editor.update(cx, |e, cx| e.focus(window, cx));
        } else {
            self.focus_handle.focus(window, cx);
        }
    }

    /// An empty, unchanged document.
    pub(super) fn is_blank(&self) -> bool {
        self.file.is_none() && !self.dirty
    }

    /// Open `path` here, then go to `anchor` (a heading) if given.
    pub(super) fn open(&mut self, path: PathBuf, anchor: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        // Where it was goes in its history.
        if self.file.as_ref().is_some_and(|old| *old != path) {
            self.remember_place(cx);
        }
        self.pending_line = None;
        self.pending_anchor = anchor;
        self.load_file(path, window, cx);
    }

    /// Ask about unsaved changes, then close this document's tab.
    pub(super) fn request_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |_, _, cx| cx.emit(DocEvent::Close));
    }

    /// Something changed on disk: if it's this document's file, act on it.
    pub(super) fn on_disk_change(&mut self, change: &Change, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else { return };
        let touched = match change {
            Change::Everything => true,
            Change::Paths(paths) => {
                let canonical = std::fs::canonicalize(&file).ok();
                paths.iter().any(|p| *p == file || Some(p) == canonical.as_ref())
            }
        };
        if touched {
            self.check_disk(window, cx);
        }
    }

    /// Markdown (with its preview) or other text, and the editor's
    /// colouring, from the file's name; for a script with no telling name,
    /// from its `#!` line.
    pub(super) fn set_kind(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) {
        self.plain_text = !library::is_markdown(path);
        let language = file_language(path, text);
        self.editor.update(cx, |e, cx| e.set_highlighter(language, cx));
    }

    /// The file has a new name (renamed, moved, or saved for the first
    /// time): its kind follows it, so `notes.md` renamed `notes.c` loses the
    /// preview and is coloured as C.
    fn renamed(&mut self, path: &Path, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        self.set_kind(path, &text, cx);
        self.sync_preview(cx);
        self.rename_vim_buffer(path, cx);
    }

    /// A file or folder was moved or renamed: follow it if it's (or holds)
    /// this document's file.
    pub(super) fn path_moved(&mut self, from: &Path, to: &Path, cx: &mut Context<Self>) {
        if let Some(file) = self.file.clone()
            && let Ok(rest) = file.strip_prefix(from)
        {
            let moved = if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) };
            self.renamed(&moved, cx);
            self.file = Some(moved);
            cx.emit(DocEvent::FileChanged);
            cx.emit(DocEvent::Changed);
        }
    }

    /// Edit, Split or Read, for this document.
    pub(super) fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.settings.layout = layout;
        // The editor is going off screen: a half-typed Vim command there
        // mustn't run later, on keys typed after coming back (security
        // review #10).
        if layout == Layout::Read {
            self.cancel_vim(cx);
        }
        // Search what's now on screen: the source, the rendered text or both.
        self.schedule_find_refresh(cx);
        cx.emit(DocEvent::ViewChanged);
        cx.notify();
    }

    pub(super) fn set_width(&mut self, width: ReadingWidth, cx: &mut Context<Self>) {
        self.settings.width = width;
        cx.emit(DocEvent::ViewChanged);
        cx.notify();
    }

    pub(super) fn load_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let read = library::read_text(&path);
        self.apply_loaded(path, read, window, cx);
    }

    /// Open `path` without blocking the window: its tab shows "Opening…"
    /// while the file is checked and read in the background (at launch, a
    /// file on an unreachable server could otherwise hang mscribe: security
    /// review #12). A file that no longer exists is reported with
    /// `DocEvent::Gone`.
    pub(super) fn open_in_background(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.file = Some(path.clone());
        self.loading = true;
        self.plain_text = !library::is_markdown(&path);
        cx.emit(DocEvent::Changed);
        cx.notify();
        let read = cx.background_executor().spawn({
            let path = path.clone();
            async move { path.is_file().then(|| library::read_text(&path)) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                // Something else was opened here meanwhile.
                if !this.loading {
                    return;
                }
                if this.file.as_ref() != Some(&path) {
                    // Renamed or moved meanwhile: read it from its new place.
                    // (Trashed: `clear_document` already stopped the wait.)
                    match this.file.clone() {
                        Some(moved) => this.open_in_background(moved, window, cx),
                        None => this.loading = false,
                    }
                    return;
                }
                this.loading = false;
                match read {
                    Some(Ok(text)) => this.apply_loaded(path, Ok(text), window, cx),
                    // It exists but can't be read (not UTF-8, too big, no
                    // permission, a network hiccup): let go of the file, so
                    // a save can't write the empty editor over it (security
                    // review #14). It's an untitled document saying why.
                    Some(Err(why)) => {
                        this.file = None;
                        this.disk_text = None;
                        this.disk_notice = None;
                        this.forget_save();
                        this.dirty = false;
                        this.status = Some(Status::error(format!(
                            "Couldn't reopen {}: {why}",
                            path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                        )));
                        cx.emit(DocEvent::FileChanged);
                        cx.emit(DocEvent::Changed);
                        cx.notify();
                    }
                    None => {
                        this.file = None;
                        cx.emit(DocEvent::Gone);
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Show a file's text that has been read.
    fn apply_loaded(
        &mut self,
        path: PathBuf,
        read: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.loading = false;
        match read {
            Ok(text) => {
                self.forget_matches_before_text_change(cx);
                self.set_kind(&path, &text, cx);
                self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
                // A new document gets a new Vim buffer, in Normal mode.
                self.vim_head = 0;
                self.dirty = false;
                self.disk_text = Some(self.editor.read(cx).value().to_string());
                self.disk_notice = None;
                self.forget_save();
                self.status = None;
                self.file = Some(path);
                // After the file is known: a help page is read-only.
                self.reset_vim(cx);
                cx.emit(DocEvent::FileChanged);
                cx.emit(DocEvent::Changed);
                self.sync_preview(cx);
                self.preview_scroll.set_offset(point(px(0.), px(0.)));
                if let Some(anchor) = self.pending_anchor.take() {
                    self.jump_to_anchor(&anchor, window, cx);
                }
                self.scroll_to_pending_line(window, cx);
            }
            Err(why) => {
                self.pending_anchor = None;
                self.pending_line = None;
                self.status = Some(Status::error(format!("Couldn't open {}: {why}", path.display())));
            }
        }
        cx.notify();
    }

    /// Recompute whether there are unsaved changes: the editor's text
    /// differs from the file on disk (or a new document has any text).
    pub(super) fn update_dirty(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // Still opening: the (empty) editor isn't the document yet.
        if self.loading {
            return;
        }
        // Changed since "Don't Save": ask again.
        self.discard_chosen = false;
        let text = self.editor.read(cx).value();
        let dirty = match &self.disk_text {
            Some(disk) => text.as_ref() != disk.as_str(),
            None => self.file.is_some() || !text.is_empty(),
        };
        if dirty != self.dirty {
            self.dirty = dirty;
            cx.emit(DocEvent::Changed);
            cx.notify();
        }
    }

    /// Compare the open file with what's on disk now, and act on any change
    /// another app made (reload, or show the changed or deleted bar). Run
    /// when the watcher reports a change, and when a document comes to the
    /// front. The file is read in the background, so one on a server that
    /// has dropped off can't hang the window (as with opening: security
    /// review #12). While a save is under way there's nothing to check: it
    /// checks again when it's done.
    pub(super) fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.saving {
            return;
        }
        let Some(file) = self.file.clone() else { return };
        self.disk_check += 1;
        let check = self.disk_check;
        let read = cx.background_executor().spawn({
            let file = file.clone();
            async move { disk::read(&file) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let on_disk = read.await;
            this.update_in(cx, |this, window, cx| {
                // A save, another check or another file since: out of date.
                if this.disk_check == check && !this.loading && !this.saving && this.file.as_ref() == Some(&file) {
                    this.act_on_disk(&file, on_disk, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Act on what `check_disk` read.
    fn act_on_disk(
        &mut self,
        file: &Path,
        (on_disk, stamp): (OnDisk, Option<disk::Stamp>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_disk = match on_disk {
            OnDisk::Text(text) => Some(text),
            OnDisk::Missing => None,
            // Not a deletion: keep what we know, and wait for a decision.
            OnDisk::Unreadable(reason) => {
                // Keep My Version was chosen for this very version: the
                // choice still holds. Rewritten since, it's asked again.
                if matches!(self.replace_chosen, disk::Replace::Version(_))
                    && self.replace_chosen.covers(stamp.as_ref())
                {
                    return;
                }
                self.replace_chosen = disk::Replace::Nothing;
                self.disk_notice = Some(DiskNotice::Unreadable(reason, stamp));
                cx.notify();
                return;
            }
        };
        let editor = self.editor.read(cx).value().to_string();
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let action = disk::check(on_disk, self.disk_text.as_deref().unwrap_or(""), &editor);
        if action != DiskAction::Ignore {
            self.replace_chosen = disk::Replace::Nothing;
        }
        match action {
            DiskAction::Ignore => {
                // Readable again, as we left it.
                if matches!(self.disk_notice, Some(DiskNotice::Unreadable(..))) {
                    self.disk_notice = None;
                }
            }
            DiskAction::InSync => {
                self.disk_text = Some(editor);
                self.disk_notice = None;
                self.update_dirty(window, cx);
            }
            DiskAction::Reload(text) => {
                self.apply_disk_text(text, window, cx);
                self.status =
                    Some(Status::info(format!("Reloaded \u{201c}{name}\u{201d}: it was changed by another app")));
            }
            DiskAction::Conflict(text) => self.disk_notice = Some(DiskNotice::Changed(text)),
            DiskAction::Deleted => {
                self.disk_text = None;
                self.disk_notice = Some(DiskNotice::Deleted);
                self.update_dirty(window, cx);
            }
        }
        cx.notify();
    }

    /// Replace the editor's text with the version on disk, changing only
    /// what differs so the cursor and scroll position stay put.
    fn apply_disk_text(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.editor.read(cx).value().to_string();
        let cursor = disk::shift_position(self.editor.read(cx).cursor(), &old, &text);
        self.vim_head = disk::shift_position(self.vim_head, &old, &text);
        let (range, with) = crate::vim::diff_edit(&old, &text);
        self.disk_text = Some(text);
        self.disk_notice = None;
        self.forget_matches_before_text_change(cx);
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(range, cx);
            e.replace(with, window, cx);
            e.set_selected_range(cursor..cursor, cx);
        });
        self.sync_preview(cx);
        self.update_dirty(window, cx);
    }

    pub(super) fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(DiskNotice::Changed(text)) = self.disk_notice.take() {
            self.apply_disk_text(text, window, cx);
        }
        cx.notify();
    }

    /// Keep the editor's version; saving will overwrite the one on disk.
    pub(super) fn keep_my_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.disk_notice.take() {
            Some(DiskNotice::Changed(text)) => self.disk_text = Some(text),
            // That version only (none to tell it by: this save only).
            Some(DiskNotice::Unreadable(_, stamp)) => {
                self.replace_chosen = stamp.map_or(disk::Replace::Anything, disk::Replace::Version)
            }
            other => self.disk_notice = other,
        }
        self.update_dirty(window, cx);
        cx.notify();
    }

    /// Close this document's tab, asking about unsaved changes first (the
    /// "Close Document" button on the deleted-file bar).
    fn close_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(window, cx);
    }

    /// Close the document without asking, back to the welcome screen.
    pub(super) fn clear_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A document still opening stops waiting (security review #15).
        self.loading = false;
        self.file = None;
        self.disk_text = None;
        self.disk_notice = None;
        self.forget_save();
        self.plain_text = true;
        self.hide_find(cx);
        self.editor.update(cx, |e, cx| {
            e.set_value("", window, cx);
            e.set_highlighter("text", cx);
        });
        self.dirty = false;
        self.sync_preview(cx);
        cx.emit(DocEvent::FileChanged);
        cx.emit(DocEvent::Changed);
        cx.notify();
    }

    fn render_disk_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notice = self.disk_notice.as_ref()?;
        let name = self
            .file
            .as_ref()
            .and_then(|f| f.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (message, primary, secondary): (String, Button, Button) = match notice {
            DiskNotice::Changed(_) => (
                format!("\u{201c}{name}\u{201d} was changed by another app, and you have unsaved edits."),
                Button::new("disk-reload")
                    .label("Reload from Disk")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.reload_from_disk(window, cx))),
                Button::new("disk-keep")
                    .label("Keep My Version")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| this.keep_my_version(window, cx))),
            ),
            DiskNotice::Unreadable(reason, _) => (
                format!(
                    "\u{201c}{name}\u{201d} was changed by another app and can\u{2019}t be read as text \
                     ({reason}). Saving would replace it."
                ),
                Button::new("disk-check-again")
                    .label("Check Again")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.check_disk(window, cx))),
                Button::new("disk-keep")
                    .label("Keep My Version")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| this.keep_my_version(window, cx))),
            ),
            DiskNotice::Deleted => (
                format!("\u{201c}{name}\u{201d} was deleted or moved by another app."),
                Button::new("disk-recreate")
                    .label("Save to Recreate")
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.save(&Save, window, cx))),
                Button::new("disk-close")
                    .label("Close Document")
                    .small()
                    .outline()
                    .on_click(cx.listener(|this, _, window, cx| this.close_document(window, cx))),
            ),
        };
        Some(
            h_flex()
                .gap_3()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().warning.opacity(0.12))
                .child(div().flex_1().text_sm().child(message))
                // What did the other app change?
                .when(matches!(notice, DiskNotice::Changed(_)), |d| {
                    d.child(
                        Button::new("disk-compare")
                            .label("Compare")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|this, _, window, cx| this.compare_disk_change(window, cx))),
                    )
                })
                .child(secondary)
                .child(primary)
                .into_any_element(),
        )
    }

    /// Send the editor's text to the preview.
    pub(super) fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        self.preview.update(cx, |p, cx| p.set_text(&text, cx));
        self.schedule_find_refresh(cx);
    }

    /// The folder links and images in the current document are relative to.
    fn document_dir(&self) -> Option<PathBuf> {
        self.file.as_ref().and_then(|f| f.parent()).map(Path::to_path_buf)
    }

    /// Follow a link clicked in the preview.
    pub(super) fn follow_link(&mut self, href: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.follow_link_from(href, self.file.clone(), window, cx);
    }

    /// Follow a link in `source`'s text: relative links resolve against its
    /// folder, and `#heading` links go to its headings. A popped-out table
    /// passes the file it came from, which this tab may no longer show
    /// (review #25).
    fn follow_link_from(&mut self, href: &str, source: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let base = source.as_ref().and_then(|f| f.parent()).map(Path::to_path_buf);
        let target = links::resolve(href, base.as_deref());
        match target {
            LinkTarget::Web(url) => cx.open_url(&url),
            LinkTarget::OtherUrl { url, scheme } => {
                let detail = format!(
                    "{}\n\nThis link uses \u{201c}{scheme}:\u{201d}, which hands it to another app.",
                    links::display_safe(&url)
                );
                self.confirm_link("Open this link in another app?", &detail, "Open Link", window, cx, move |_, cx| {
                    cx.open_url(&url)
                });
            }
            LinkTarget::Anchor(anchor) => match anchor_action(self.file.as_deref(), source.as_deref()) {
                AnchorAction::Jump => self.jump_from_here(&anchor, window, cx),
                AnchorAction::Open(path) => cx.emit(DocEvent::Open { path, anchor: Some(anchor) }),
                AnchorAction::Nothing => {}
            },
            LinkTarget::Markdown { path, anchor } => {
                if self.file.as_ref() == Some(&path) {
                    if let Some(anchor) = anchor {
                        self.jump_from_here(&anchor, window, cx);
                    }
                } else {
                    cx.emit(DocEvent::Open { path, anchor });
                }
            }
            // The real file (after symlinks) is what gets opened or shown.
            LinkTarget::Text(path) => cx.emit(DocEvent::Open { path, anchor: None }),
            LinkTarget::File { resolved, risk: FileRisk::Safe, .. } => super::open_with_macos(&resolved, cx),
            LinkTarget::File { path, resolved, risk: FileRisk::Ask } => {
                let name = Self::file_name_safe(&path);
                let detail = format!("{}\n\nIt will open in its default app.", Self::target_text(&path, &resolved));
                self.confirm_link(
                    &format!("Open \u{201c}{name}\u{201d}?"),
                    &detail,
                    "Open",
                    window,
                    cx,
                    move |this, cx| {
                        // The dialog may have been open a while: the file could have
                        // been swapped (for a symlink to something dangerous) since
                        // the click. Open it only if it's still exactly what was shown.
                        let (risk_now, resolved_now) = links::file_risk(&path);
                        if risk_now == FileRisk::Ask && resolved_now == resolved {
                            super::open_with_macos(&resolved, cx);
                        } else {
                            this.status = Some(Status::error(format!(
                                "Not opened: \u{201c}{}\u{201d} changed after you clicked the link",
                                path.display()
                            )));
                            cx.notify();
                        }
                    },
                );
            }
            LinkTarget::File { path, resolved, risk } => {
                // Never opened from a link. Finder lets the user look, and open
                // it deliberately if they trust it.
                let name = Self::file_name_safe(&path);
                let (title, why) = if risk == FileRisk::Dangerous {
                    (
                        format!("\u{201c}{name}\u{201d} could run code"),
                        "Apps, scripts, installers and folders aren't opened from links, because they could run code on your Mac.",
                    )
                } else {
                    (
                        format!("mscribe doesn't open \u{201c}{name}\u{201d} from links"),
                        "Links only open images, PDFs, text and common document types.",
                    )
                };
                let detail =
                    format!("{}\n\n{why} You can show it in Finder instead.", Self::target_text(&path, &resolved));
                self.confirm_link(&title, &detail, "Show in Finder", window, cx, move |_, cx| {
                    cx.reveal_path(&resolved)
                });
            }
            LinkTarget::Missing(path) => {
                self.status = Some(Status::error(format!("Link target not found: {}", path.display())));
                cx.notify();
            }
        }
    }

    /// Ask before following a link, showing where it really goes; run
    /// `action` only if the user picks `confirm`.
    fn confirm_link(
        &mut self,
        message: &str,
        detail: &str,
        confirm: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        action: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let rx = window.prompt(PromptLevel::Warning, message, Some(detail), &[confirm, "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if let Ok(0) = rx.await {
                this.update(cx, action).ok();
            }
        })
        .detach();
    }

    /// A file's name, safe to show (hidden characters made visible).
    fn file_name_safe(path: &Path) -> String {
        links::display_safe(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// The path a link names and, if a symlink leads elsewhere, the real
    /// file, safe to show.
    fn target_text(path: &Path, resolved: &Path) -> String {
        let shown = links::display_safe(&path.display().to_string());
        if path == resolved {
            shown
        } else {
            format!("{shown}\n\u{2192} which is really: {}", links::display_safe(&resolved.display().to_string()))
        }
    }

    /// Scroll the preview to a heading and put the editor cursor on it.
    /// A link to a heading in this document: if there is one, where it was
    /// read from goes in the history first (Back returns there).
    fn jump_from_here(&mut self, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        if links::find_heading(&self.editor.read(cx).value(), anchor).is_some() {
            self.remember_place(cx);
        }
        self.jump_to_anchor(anchor, window, cx);
    }

    pub(super) fn jump_to_anchor(&mut self, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let Some(offset) = links::find_heading(&text, anchor) else {
            self.status = Some(Status::error(format!("No heading \u{201c}{anchor}\u{201d} in this document")));
            cx.notify();
            return;
        };
        let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
        let cursor = if self.vim_active() { offset } else { end };
        self.vim_head = cursor;
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(cursor..cursor, cx);
            e.focus(window, cx);
        });
        self.status = None;
        self.reveal_in_preview(offset..end, 20, cx);
        cx.notify();
    }

    /// Scroll the preview to the text rendered from `source` (a range in the
    /// Markdown). Reveal works on rendered-text positions, so convert first.
    /// Just after a file opens the preview may still be parsing it, so retry
    /// for a moment before giving up.
    fn reveal_in_preview(&mut self, source: std::ops::Range<usize>, attempts: usize, cx: &mut Context<Self>) {
        let revealed = self.preview.update(cx, |p, cx| match p.rendered_text().range_for_source(source.clone()) {
            Some(range) => p.reveal_range(range, cx).is_ok(),
            None => false,
        });
        if revealed || attempts == 0 {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
            this.update(cx, |this, cx| this.reveal_in_preview(source, attempts - 1, cx)).ok();
        })
        .detach();
    }

    pub(super) fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save_with(None, window, cx);
    }

    /// A document change (closed, another file opened): a save under way
    /// is for the old one, so it's let go of, and so is what was chosen.
    fn forget_save(&mut self) {
        self.saving = false;
        self.save_id += 1;
        self.disk_check += 1;
        self.queued_saves.clear();
        self.replace_chosen = disk::Replace::Nothing;
    }

    /// The save panel for this untitled document closed with `path`. If a
    /// file was opened into it meanwhile (the panel doesn't block the
    /// window), it's no longer the document the panel was for: nothing is
    /// saved (security review #6, #8). Each document is its own view, so the
    /// save can't land in another tab's document.
    #[cfg(test)]
    pub(super) fn finish_save_as(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.finish_save_as_with(path, Some(Box::new(then)), window, cx);
    }

    fn finish_save_as_with(&mut self, path: PathBuf, then: Option<AfterSave>, window: &mut Window, cx: &mut Context<Self>) {
        if self.file.is_some() {
            self.status = Some(Status::error("Not saved: a file was opened in that tab while the save panel was open"));
            cx.emit(DocEvent::Changed);
            cx.notify();
            return;
        }
        self.renamed(&path, cx);
        self.file = Some(path);
        // The save panel asked before replacing a file that's there.
        self.replace_chosen = disk::Replace::Anything;
        self.save_with(then, window, cx);
    }

    /// Save, asking for a location if the document has never been saved,
    /// then run `then` if the save succeeded.
    pub(super) fn save_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.save_with(Some(Box::new(then)), window, cx);
    }

    /// Save; then run `then`, if any, once it's saved. If there are unsaved
    /// edits again by then (typed while it was saving), `then` is asked
    /// about first, as closing a document with unsaved edits is.
    fn save_with(&mut self, then: Option<AfterSave>, window: &mut Window, cx: &mut Context<Self>) {
        // Help pages are part of the app: never changed.
        if self.is_help() {
            self.status = Some(Status::info("Help pages can\u{2019}t be changed"));
            cx.notify();
            return;
        }
        // Never write the empty editor of a document still opening over
        // its file.
        if self.loading {
            self.status = Some(Status::error("Not saved: the document is still opening"));
            cx.notify();
            return;
        }
        let Some(path) = self.file.clone() else {
            let dir = self
                .folder_paths
                .first()
                .cloned()
                .unwrap_or_else(|| crate::settings::app_dir().join("../../../Documents"));
            let rx = cx.prompt_for_new_path(&dir, Some("Untitled"));
            // The panel doesn't block the window; `this` is this document,
            // whichever tab is in front when it closes.
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(path))) = rx.await else { return };
                this.update_in(cx, |this, window, cx| this.finish_save_as_with(path, then, window, cx)).ok();
            })
            .detach();
            return;
        };
        // One at a time, in order: this one's text may be newer.
        if self.saving {
            self.queued_saves.push(then);
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        let last_known = self.disk_text.clone();
        let chosen = std::mem::take(&mut self.replace_chosen);
        self.saving = true;
        self.save_id += 1;
        let id = self.save_id;
        // A check started before this save would read the old file.
        self.disk_check += 1;
        // Checked and written in the background, so a file on a server that
        // has dropped off can't hang the window. Don't write over another
        // app's changes mscribe hasn't seen: the watcher can be late or miss
        // them, and the changed bar may be up. (One made in the moment
        // between the read and the write can still be lost: closing that
        // would need file locking.)
        let job = cx.background_executor().spawn({
            let (path, text) = (path.clone(), text.clone());
            async move {
                match disk::before_save(disk::read(&path), last_known.as_deref(), &text, &chosen) {
                    BeforeSave::Write => Ok(crate::fsutil::write_atomic(&path, text.as_bytes()).map_err(|e| e.to_string())),
                    refused => Err(refused),
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcome = job.await;
            this.update_in(cx, |this, window, cx| this.finish_save(id, path, text, outcome, then, window, cx)).ok();
        })
        .detach();
    }

    /// A background save is done: `outcome` is the write's result, or why
    /// the check refused it.
    #[allow(clippy::too_many_arguments)]
    fn finish_save(
        &mut self,
        id: u64,
        path: PathBuf,
        text: String,
        outcome: Result<Result<(), String>, BeforeSave>,
        then: Option<AfterSave>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // The document changed while it was saving: not this one's save.
        if id != self.save_id {
            return;
        }
        self.saving = false;
        self.disk_check += 1;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        // Renamed, closed or another file opened while it was saving: what
        // was written isn't this document's file any more.
        if self.loading || self.file.as_ref() != Some(&path) {
            self.queued_saves.clear();
            return;
        }
        let mut saved = false;
        match outcome {
            Ok(Ok(())) => {
                self.disk_text = Some(text);
                self.disk_notice = None;
                self.status = None;
                // Edits made while it was saving are still unsaved.
                self.update_dirty(window, cx);
                // Remembered, watched, and maybe new in a sidebar folder.
                cx.emit(DocEvent::FileChanged);
                saved = true;
            }
            Ok(Err(err)) => {
                self.status = Some(Status::error(format!("Couldn't save {}: {err}", path.display())));
            }
            Err(BeforeSave::Changed(theirs)) => {
                let editor = self.editor.read(cx).value();
                if self.disk_text.as_deref() == Some(editor.as_ref()) {
                    // No edits to lose: take theirs.
                    self.apply_disk_text(theirs, window, cx);
                    self.status = Some(Status::info(format!(
                        "Not saved: \u{201c}{name}\u{201d} was changed by another app, so it was reloaded"
                    )));
                } else {
                    self.disk_notice = Some(DiskNotice::Changed(theirs));
                    self.status = Some(Status::error(format!(
                        "Not saved: \u{201c}{name}\u{201d} was changed by another app. Compare, reload or keep your version first."
                    )));
                }
            }
            Err(BeforeSave::Unreadable(reason, stamp)) => {
                self.disk_notice = Some(DiskNotice::Unreadable(reason, stamp));
                self.status = Some(Status::error(format!(
                    "Not saved: \u{201c}{name}\u{201d} can\u{2019}t be read to check another app hasn\u{2019}t changed it"
                )));
            }
            Err(BeforeSave::Write) => unreachable!("a save that may write is written"),
        }
        cx.emit(DocEvent::Changed);
        cx.notify();
        let queued = std::mem::take(&mut self.queued_saves);
        if !saved {
            // Refused or failed: so are those asked for meanwhile (the
            // reason is on screen), and what they'd have run doesn't.
            return;
        }
        // Changes skipped while it was saving.
        self.check_disk(window, cx);
        let more = !queued.is_empty() && self.file.as_ref() == Some(&path);
        let mut then = then;
        if let Some(now) = then.take_if(|_| !self.dirty || !more) {
            // Edits typed while it was saving would be lost to a close or
            // a reload: ask about them first.
            if self.dirty { self.confirm_discard(window, cx, now) } else { now(self, window, cx) }
        }
        // Saves asked for meanwhile: one more save, then what each runs
        // (this one's too, if it waits for the edits that save writes).
        // Not if the follow-up went on to another file (Back, a close).
        if more && !self.loading && self.file.as_ref() == Some(&path) {
            let thens: Vec<AfterSave> = then.into_iter().chain(queued.into_iter().flatten()).collect();
            let then: Option<AfterSave> = (!thens.is_empty()).then(|| {
                Box::new(move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    for then in thens {
                        then(this, window, cx);
                    }
                }) as AfterSave
            });
            self.save_with(then, window, cx);
        }
    }

    /// Run `then` now if there are no unsaved changes; otherwise ask first
    /// (Save / Don't Save / Cancel).
    pub(super) fn confirm_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.dirty {
            then(self, window, cx);
            return;
        }
        let name = self
            .file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into());
        // Review Changes… needs a saved version to compare with.
        let can_review = self.file.is_some() && self.disk_text.is_some();
        let buttons: &[&str] = if can_review {
            &["Save", "Review Changes\u{2026}", "Don't Save", "Cancel"]
        } else {
            &["Save", "Don't Save", "Cancel"]
        };
        let rx = window.prompt(
            PromptLevel::Warning,
            &format!("Save changes to \u{201c}{name}\u{201d}?"),
            Some("Your changes will be lost if you don't save them."),
            buttons,
            cx,
        );
        let labels: Vec<&'static str> = buttons.to_vec();
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            this.update_in(cx, |this, window, cx| match labels.get(answer).copied() {
                Some("Save") => this.save_then(window, cx, then),
                // Not marked saved: if what this is part of (quitting, say)
                // is cancelled later, the changes are still asked about.
                Some("Don't Save") => {
                    this.discard_chosen = true;
                    then(this, window, cx);
                }
                Some(l) if l.starts_with("Review") => this.review_before_save(Box::new(then), window, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let base = self.document_dir();
        let tooltip_base = base.clone();
        // Images may come only from the document's folder and the sidebar folders.
        let image_roots: Vec<PathBuf> = base.iter().cloned().chain(self.folder_paths.iter().cloned()).collect();
        let image = allowed_image(base.clone(), image_roots);
        let preview_image = image.clone();
        // A popped-out table follows links and loads images by the same rules.
        let table_view = view.clone();
        let table_base = base.clone();
        let table_source = self.file.clone();
        let scroll = self.preview_scroll.clone();
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let muted = cx.theme().muted_foreground;

        let size = self.settings.text_size;
        let column = div()
            .w_full()
            .mx_auto()
            .px_10()
            .py_8()
            .when_some(self.settings.width.max(size), |d, w| d.max_w(w))
            .font_family(self.reading_family.clone())
            .text_size(px(size))
            .line_height(relative(self.settings.reading_line_height))
            .child(
                TextView::new(&self.preview)
                    .style(
                        TextViewStyle::default()
                            .table(table)
                            // Headings scale with the text size.
                            .heading_font_size(move |level, _| px(size * fonts::heading_scale(level))),
                    )
                    .selectable(true)
                    .on_link_click(move |href, _, window, cx| {
                        let href = href.to_string();
                        view.update(cx, |this, cx| this.follow_link(&href, window, cx)).ok();
                    })
                    .link_tooltip(move |href, window, cx| {
                        Tooltip::new(links::describe(href, tooltip_base.as_deref())).build(window, cx)
                    })
                    .image_source(move |uri| preview_image(uri))
                    .on_reveal(move |bounds, window, _| {
                        // Bring the heading near the top of the preview.
                        let top = scroll.bounds().top();
                        let mut offset = scroll.offset();
                        offset.y -= bounds.top() - top - px(24.);
                        offset.y = offset.y.min(px(0.)).max(-scroll.max_offset().y);
                        scroll.set_offset(offset);
                        window.refresh();
                    })
                    .table_actions(move |table: &TableData, _, _| {
                        let table = table.clone();
                        let (view, base, image) = (table_view.clone(), table_base.clone(), image.clone());
                        let source = table_source.clone();
                        let info = format!(
                            "{} columns · {} rows · scroll sideways if cut off",
                            table.headers.len(),
                            table.rows.len()
                        );
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xs().text_color(muted).child(info))
                            .child(Button::new("pop-out").label("Open in Window ↗").xsmall().outline().on_click(
                                move |_, window, cx| {
                                    // Links are followed by this document, in its window.
                                    let handle = window.window_handle();
                                    let view = view.clone();
                                    let base = base.clone();
                                    // Links resolve against the file the table came from, even
                                    // if this tab shows another one by then (review #25).
                                    let source = source.clone();
                                    let links = crate::table_window::TableLinks {
                                        follow: Arc::new(move |href: &str, cx: &mut App| {
                                            let href = href.to_string();
                                            let (view, source) = (view.clone(), source.clone());
                                            let _ = handle.update(cx, move |_, window, cx| {
                                                window.activate_window();
                                                view.update(cx, |this, cx| {
                                                    this.follow_link_from(&href, source, window, cx)
                                                })
                                                .ok();
                                            });
                                        }),
                                        describe: Arc::new(move |href: &str| links::describe(href, base.as_deref())),
                                        image: image.clone(),
                                    };
                                    crate::table_window::open(table.clone(), links, cx)
                                },
                            ))
                    }),
            );

        div()
            .id("preview-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.preview_scroll)
            .on_scroll(cx.listener(|this, _, window, cx| this.scrolled(scroll_sync::Leader::Preview, window, cx)))
            .child(column)
    }

    fn render_welcome(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child("No document open"))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Pick a file in the sidebar, or open a file or folder with ⌘O."),
            )
            .child(
                Button::new("welcome-open")
                    .label("Open…")
                    .primary()
                    .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFile), cx)),
            )
    }
}

impl Render for DocView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // While Vim is on, ⌘Z / Edit → Undo use Vim's history so the two never disagree.
        let editor = div()
            .size_full()
            // The pane being scrolled or typed in leads scroll sync.
            .on_scroll(cx.listener(|this, _, window, cx| this.scrolled(scroll_sync::Leader::Editor, window, cx)))
            .on_key_down(cx.listener(|this, _, window, cx| this.scrolled(scroll_sync::Leader::Editor, window, cx)))
            .capture_action(cx.listener(|this, _: &Undo, window, cx| {
                if this.vim_owns_undo() {
                    cx.stop_propagation();
                    this.vim_undo_redo(true, 1, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Redo, window, cx| {
                if this.vim_owns_undo() {
                    cx.stop_propagation();
                    this.vim_undo_redo(false, 1, window, cx);
                }
            }))
            // ⌘V goes to Vim too, as typed text (the editor is read-only).
            .capture_action(cx.listener(|this, _: &Paste, window, cx| {
                if this.vim_owns_undo() {
                    cx.stop_propagation();
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        this.vim_paste(&text, window, cx);
                    }
                }
            }))
            .child(
                Editor::new(&self.editor)
                    .readonly(self.editor_readonly)
                    .h_full()
                    .bordered(false)
                    .font_family(self.mono_family.clone())
                    // Code reads best a little smaller than prose.
                    .text_size(px(self.settings.text_size * 0.875))
                    .line_height(relative(self.settings.editor_line_height)),
            );
        let body: AnyElement = if self.loading {
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(cx.theme().muted_foreground)
                .child(format!("Opening \u{201c}{}\u{201d}\u{2026}", links::display_safe(&self.title())))
                .into_any_element()
        } else if self.is_blank() {
            self.render_welcome(cx).into_any_element()
        } else if self.plain_text {
            // Other text files have no preview.
            editor.into_any_element()
        } else {
            match self.settings.layout {
                Layout::Edit => editor.into_any_element(),
                Layout::Read => self.render_preview(cx).into_any_element(),
                Layout::Split => h_resizable("split")
                    .child(resizable_panel().child(editor))
                    .child(resizable_panel().child(self.render_preview(cx)))
                    .into_any_element(),
            }
        };
        self.repaint_matches_if_theme_changed(cx);
        let find_bar = self.render_find_bar(cx);
        let disk_notice = self.render_disk_notice(cx);
        let review = self.render_review(cx);

        v_flex()
            .id("doc")
            .relative()
            .size_full()
            .key_context("MscribeDocument")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::find_and_replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::use_selection_for_find))
            .on_action(cx.listener(Self::compare_with_saved))
            .on_action(cx.listener(|this, _: &ShowEdit, _, cx| this.set_layout(Layout::Edit, cx)))
            .on_action(cx.listener(|this, _: &ShowSplit, _, cx| this.set_layout(Layout::Split, cx)))
            .on_action(cx.listener(|this, _: &ShowRead, _, cx| this.set_layout(Layout::Read, cx)))
            .on_action(cx.listener(|this, _: &WidthReadable, _, cx| this.set_width(ReadingWidth::Readable, cx)))
            .on_action(cx.listener(|this, _: &WidthWide, _, cx| this.set_width(ReadingWidth::Wide, cx)))
            .on_action(cx.listener(|this, _: &WidthFull, _, cx| this.set_width(ReadingWidth::Full, cx)))
            .children(disk_notice)
            .children(find_bar)
            .child(div().flex_1().min_h_0().child(body))
            // Over the document.
            .children(review)
    }
}

/// Where the preview's (and its table windows') images may load from: the
/// document's folder and the sidebar folders. Web images and anything
/// outside those folders show nothing, whatever GPUI could fetch.
fn allowed_image(base: Option<PathBuf>, roots: Vec<PathBuf>) -> crate::table_window::ImageRule {
    Arc::new(move |uri: &SharedUri| match links::image_decision(uri.as_ref(), base.as_deref(), &roots) {
        links::ImageDecision::Local(path) => ImageSource::from(path),
        links::ImageDecision::Data => ImageSource::from(uri.clone()),
        links::ImageDecision::Blocked => ImageSource::from(PathBuf::from("/nonexistent/mscribe-image-blocked")),
    })
}

/// What a `#heading` link from `source`'s text does in a tab showing `current`.
#[derive(Debug, PartialEq)]
enum AnchorAction {
    /// The tab still shows the link's document: scroll to the heading.
    Jump,
    /// The tab shows another file now: open the link's document at the heading.
    Open(PathBuf),
    /// The link came from an unsaved document that's no longer shown.
    Nothing,
}

fn anchor_action(current: Option<&Path>, source: Option<&Path>) -> AnchorAction {
    match source {
        _ if current == source => AnchorAction::Jump,
        Some(path) => AnchorAction::Open(path.to_path_buf()),
        None => AnchorAction::Nothing,
    }
}

#[cfg(test)]
mod anchor_tests {
    use super::{AnchorAction, anchor_action};
    use std::path::{Path, PathBuf};

    #[test]
    fn heading_links_go_to_the_document_they_came_from() {
        let (a, b) = (Path::new("/notes/a.md"), Path::new("/notes/b.md"));
        assert_eq!(anchor_action(Some(a), Some(a)), AnchorAction::Jump);
        assert_eq!(anchor_action(None, None), AnchorAction::Jump);
        // The tab moved on to b.md after the table popped out of a.md.
        assert_eq!(anchor_action(Some(b), Some(a)), AnchorAction::Open(PathBuf::from("/notes/a.md")));
        // Popped out of an unsaved document, which has since been replaced.
        assert_eq!(anchor_action(Some(b), None), AnchorAction::Nothing);
    }
}

/// The source pane's selection is drawn inverted while it has the keyboard
/// (by the patched gpui-base, as in every text field; vendor/README.md).
#[cfg(test)]
mod selection_tests {
    use crate::app::MainWindow;
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::{TestAppContext, VisualTestContext};

    #[gpui_kit::test]
    fn a_selection_in_the_focused_editor_is_inverted(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (view, cx): (_, &mut VisualTestContext) =
            cx.add_window_view(|window, cx| MainWindow::new(None, false, window, cx));
        let doc = view.read_with(cx, |this, _| this.doc().clone());
        doc.update_in(cx, |d, window, cx| {
            d.editor.update(cx, |e, cx| {
                e.set_value("Find the build here", window, cx);
                e.set_selected_range(5..14, cx);
                e.focus(window, cx);
            });
            // Unsaved text, so the editor is shown (and gets its colours) rather than the welcome.
            d.update_dirty(window, cx);
        });
        // A test window isn't active until it's activated, as a real one is when in front.
        cx.update(|window, _| window.activate_window());
        cx.run_until_parked();
        VisualTestContext::update(cx, |window, cx| window.draw(cx).clear(cx));
        let inverted = doc.update_in(cx, |d, window, cx| d.editor.read(cx).inverted_selection(window));
        let inverted = inverted.expect("the selection is inverted");
        assert_eq!(inverted.range, 5..14);
        let (page, text) = cx.update(|_, cx| (cx.theme().background, cx.theme().foreground));
        let fill = gpui_kit::base::input::selection_fill(page, text, gpui_kit::base::input::SELECTION_STRENGTH);
        let selected_text = gpui_kit::base::input::mark_text(page, text, fill);
        assert_eq!((inverted.style.color, inverted.style.background_color), (Some(selected_text), Some(fill)));

        // Without the keyboard, no inversion.
        doc.update_in(cx, |d, window, cx| d.focus_handle.focus(window, cx));
        cx.run_until_parked();
        let inverted = doc.update_in(cx, |d, window, cx| d.editor.read(cx).inverted_selection(window));
        assert!(inverted.is_none(), "inverted without focus");
    }
}
