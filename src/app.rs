//! The main mscribe window: folder sidebar, editor, live preview.

mod files_panel;
mod find;
mod menus;
mod review;
mod scroll_sync;
mod sidebar;
#[cfg(test)]
mod tab_tests;
mod tabs;
mod vim_adapter;
mod windows;

pub use menus::ShowSettings;
use menus::{
    ActualSize, Bigger, CloseWindow, DuplicateDocument, MoveDocument, RenameDocument, ShowDocumentInFinder, Smaller,
};
pub use menus::{key_bindings, register_app_actions};
pub use windows::{front as front_window, open_window};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::base::{Selectable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, RangeDecorationCollection, Redo, Undo};
use gpui_kit::component::text::{TableData, TextView, TextViewState, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry, h_resizable, resizable_panel,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::disk::{self, DiskAction};
use crate::fonts;
use crate::library::{self, Node};
use crate::links::{self, FileRisk, LinkTarget};
use crate::settings::{Layout, ReadingWidth, Settings, ThemeChoice};
use crate::terminal_theme::MarkdownPalette;
use crate::theme_store::ThemeStore;
use crate::vim::{Vim, history::History};
use crate::watcher::{Change, Watcher};

actions!(
    mscribe,
    [
        AddFolder,
        OpenFile,
        Save,
        ImportTheme,
        ToggleSidebar,
        ShowEdit,
        ShowSplit,
        ShowRead,
        WidthReadable,
        WidthWide,
        WidthFull,
        ToggleVim,
        ToggleVimHistory,
        ToggleSyncScrolling,
        Quit,
    ]
);

impl ReadingWidth {
    /// The column's maximum width. It scales with the text size, so a
    /// readable line keeps about the same number of characters.
    fn max(self, text_size: f32) -> Option<Pixels> {
        match self {
            ReadingWidth::Readable => Some(px(text_size * 45.)),
            ReadingWidth::Wide => Some(px(text_size * 70.)),
            ReadingWidth::Full => None,
        }
    }
}

/// A folder in the sidebar and its scanned contents.
struct Folder {
    path: PathBuf,
    /// `None` while the first scan is running.
    tree: Option<Node>,
    /// The folder no longer exists (found by the background scan).
    missing: bool,
}

/// Something another app did to the open file.
enum DiskNotice {
    /// Changed on disk while there were unsaved edits; holds the disk text.
    Changed(String),
    Deleted,
}

pub struct MainWindow {
    settings: Settings,
    folders: Vec<Folder>,
    expanded: HashSet<PathBuf>,
    file: Option<PathBuf>,
    /// Whether the editor's text differs from the file on disk.
    dirty: bool,
    /// The file's text as last loaded or saved; `None` when it isn't on disk
    /// (a new document, or one deleted by another app).
    disk_text: Option<String>,
    /// A change made by another app that needs a decision.
    disk_notice: Option<DiskNotice>,
    watcher: Option<Watcher>,
    editor: Entity<EditorState>,
    themes: ThemeStore,
    palette: Option<MarkdownPalette>,
    /// A short message for the status bar: information, or an error.
    status: Option<Status>,
    focus_handle: FocusHandle,
    vim: Vim,
    /// Vim's cursor in Visual modes, where the editor's caret sits at the
    /// selection edge instead.
    vim_head: usize,
    vim_message: Option<SharedString>,
    block_cursor: Option<RangeDecorationCollection>,
    block_cursor_at: Option<std::ops::Range<usize>>,
    /// Undo history while Vim is on: one step per Vim change.
    vim_undo: History,
    /// The rendered preview, kept in step with the editor.
    preview: Entity<TextViewState>,
    preview_scroll: ScrollHandle,
    /// A heading to jump to once the file being opened has loaded.
    pending_anchor: Option<String>,
    /// The open file isn't Markdown: shown in the editor only.
    plain_text: bool,
    /// Find: the bar, the query and its matches in this document.
    find: find::FindState,
    /// Split view's scroll sync.
    scroll_sync: scroll_sync::ScrollSync,
    /// Find in Files, the sidebar's Search mode.
    files_search: files_panel::FilesSearch,
    /// The review-changes panel, when open.
    review: Option<review::Review>,
    /// A sidebar row being renamed in place.
    rename: Option<sidebar::Rename>,
    /// This window's own handle, for menus built outside a render.
    weak_self: WeakEntity<Self>,
    /// Installed font families, read once at startup.
    installed_fonts: std::collections::BTreeSet<String>,
    /// The resolved fonts in use (a removed font falls back to the default).
    reading_family: SharedString,
    mono_family: SharedString,
    subscriptions: Vec<Subscription>,
    /// The current document's editor subscriptions (they move with it
    /// between tabs).
    doc_subscriptions: Vec<Subscription>,
    /// The window's tabs, in order: `None` is the active one, whose document
    /// is in the fields above; the others are parked.
    tabs: Vec<Option<tabs::Doc>>,
    active_tab: usize,
}

impl MainWindow {
    /// `open` is a file given on the command line (`mscribe notes.md`),
    /// opened in place of the last file from the previous session.
    /// `restore_last` reopens the last file when `open` is `None` (at
    /// launch; not for File › New Window).
    pub fn new(open: Option<PathBuf>, restore_last: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        let (editor, preview, doc_subscriptions) = tabs::new_editor(&settings, window, cx);
        let mut subs = Vec::new();
        subs.push(cx.observe_window_activation(window, |this, window, cx| this.became_active(window, cx)));
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.theme == ThemeChoice::System {
                this.apply_theme(window, cx);
            }
        }));

        let expanded = settings.folders.iter().cloned().collect();
        let folders = settings.folders.iter().map(|p| Folder { path: p.clone(), tree: None, missing: false }).collect();
        let mut this = Self {
            settings,
            folders,
            expanded,
            file: None,
            dirty: false,
            disk_text: None,
            disk_notice: None,
            watcher: None,
            editor,
            themes: ThemeStore::load(),
            palette: None,
            status: None,
            focus_handle: cx.focus_handle(),
            vim: vim_adapter::new_vim(),
            vim_head: 0,
            vim_message: None,
            block_cursor: None,
            block_cursor_at: None,
            vim_undo: History::default(),
            preview,
            preview_scroll: ScrollHandle::new(),
            pending_anchor: None,
            plain_text: false,
            find: find::FindState::default(),
            scroll_sync: scroll_sync::ScrollSync::default(),
            files_search: files_panel::FilesSearch::default(),
            review: None,
            rename: None,
            weak_self: cx.entity().downgrade(),
            installed_fonts: fonts::installed_families(cx),
            reading_family: fonts::SYSTEM_FONT.into(),
            mono_family: fonts::DEFAULT_MONO.into(),
            subscriptions: subs,
            doc_subscriptions,
            tabs: vec![None],
            active_tab: 0,
        };
        this.install_vim(window, cx);
        this.refresh_menus(cx);
        this.start_watching(window, cx);
        for ix in 0..this.folders.len() {
            this.rescan(ix, cx);
        }
        this.apply_theme(window, cx);
        let last = if restore_last { this.settings.last_file.clone() } else { None };
        if let Some(path) = open.or(last).filter(|p| p.exists()) {
            this.load_file(path, window, cx);
        }
        this.install_close_guard(window, cx);
        this.focus_handle.focus(window, cx);
        this
    }

    // ---- Folders ---------------------------------------------------------

    fn add_folder(&mut self, _: &AddFolder, _: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update(cx, |this, cx| this.add_folder_paths(paths, cx)).ok();
        })
        .detach();
    }

    /// Add folders to the sidebar, skipping any already there.
    pub(crate) fn add_folder_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if self.folders.iter().any(|f| f.path == path) {
                continue;
            }
            // An app or installer is a folder too, but never a sidebar folder.
            if library::is_package(&path) {
                self.status =
                    Some(Status::error(format!("{} is an app or package, not a folder of notes", path.display())));
                continue;
            }
            self.expanded.insert(path.clone());
            self.settings.folders.push(path.clone());
            self.folders.push(Folder { path, tree: None, missing: false });
            self.rescan(self.folders.len() - 1, cx);
        }
        self.save_settings(cx);
        self.refresh_watches();
        cx.notify();
    }

    /// Remove a folder from the sidebar (its files aren't touched). A
    /// document open from it closes too, after asking about unsaved changes,
    /// unless another sidebar folder still contains it.
    fn remove_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        let closes_open = self.file.as_ref().is_some_and(|f| {
            f.starts_with(&path) && !self.folders.iter().any(|o| o.path != path && f.starts_with(&o.path))
        });
        let go = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if closes_open {
                this.clear_document(window, cx);
            }
            this.folders.retain(|f| f.path != path);
            this.settings.folders.retain(|p| *p != path);
            this.save_settings(cx);
            this.refresh_watches();
            cx.notify();
        };
        if closes_open {
            self.confirm_discard(window, cx, go);
        } else {
            go(self, window, cx);
        }
    }

    /// Scan a folder on a background thread.
    fn rescan(&mut self, ix: usize, cx: &mut Context<Self>) {
        let path = self.folders[ix].path.clone();
        let scan_path = path.clone();
        let task = cx.background_executor().spawn(async move { (library::scan(&scan_path), !scan_path.is_dir()) });
        cx.spawn(async move |this, cx| {
            let (tree, missing) = task.await;
            this.update(cx, |this, cx| {
                if let Some(folder) = this.folders.iter_mut().find(|f| f.path == path) {
                    folder.tree = Some(tree);
                    folder.missing = missing;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- Files -----------------------------------------------------------

    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = rx.await else { return };
            let Some(path) = paths.pop() else { return };
            this.update_in(cx, |this, window, cx| this.open_path(path, window, cx)).ok();
        })
        .detach();
    }

    /// Open `path`, first asking about unsaved changes.
    /// Open `path` here: in the tab already showing it, else in this tab,
    /// or in a new tab if this one has unsaved changes.
    pub(crate) fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tab_with_file(&path) {
            self.activate_tab(ix, window, cx);
        } else if self.dirty {
            self.open_in_new_tab(path, window, cx);
        } else {
            self.load_file(path, window, cx);
        }
    }

    fn load_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match library::read_text(&path) {
            Ok(text) => {
                // Markdown gets the preview; other text files open editor-only.
                self.plain_text = !library::is_markdown(&path);
                let language = editor_language(&path);
                self.editor.update(cx, |e, cx| e.set_highlighter(language, cx));
                self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
                // A new document starts in Normal mode; command history carries over.
                let (ex, search) =
                    (std::mem::take(&mut self.vim.ex_history), std::mem::take(&mut self.vim.search_history));
                self.vim = Vim::default();
                self.vim.ex_history = ex;
                self.vim.search_history = search;
                self.vim_head = 0;
                self.vim_message = None;
                self.vim_undo.clear();
                self.apply_vim_mode(cx);
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                window.set_window_title(&format!("{name} — mscribe"));
                window.set_window_edited(false);
                self.dirty = false;
                self.disk_text = Some(self.editor.read(cx).value().to_string());
                self.disk_notice = None;
                self.status = None;
                self.settings.last_file = Some(path.clone());
                self.file = Some(path);
                self.save_settings(cx);
                self.refresh_watches();
                self.sync_preview(cx);
                self.preview_scroll.set_offset(point(px(0.), px(0.)));
                if let Some(anchor) = self.pending_anchor.take() {
                    self.jump_to_anchor(&anchor, window, cx);
                }
            }
            Err(why) => {
                self.pending_anchor = None;
                self.status = Some(Status::error(format!("Couldn't open {}: {why}", path.display())));
            }
        }
        cx.notify();
    }

    /// Recompute whether there are unsaved changes: the editor's text
    /// differs from the file on disk (or a new document has any text).
    fn update_dirty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let dirty = match &self.disk_text {
            Some(disk) => text.as_ref() != disk.as_str(),
            None => self.file.is_some() || !text.is_empty(),
        };
        if dirty != self.dirty {
            self.dirty = dirty;
            window.set_window_edited(dirty);
            cx.notify();
        }
    }

    // ---- Changes on disk -------------------------------------------------

    fn start_watching(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        match Watcher::new(tx) {
            Ok(w) => self.watcher = Some(w),
            Err(err) => {
                eprintln!("mscribe: not watching for changes on disk: {err}");
                return;
            }
        }
        self.refresh_watches();
        cx.spawn_in(window, async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(change) = rx.next().await {
                if this.update_in(cx, |this, window, cx| this.on_disk_change(change, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Watch every sidebar folder, and the open file's folder when it isn't
    /// inside one of them.
    fn refresh_watches(&mut self) {
        let Some(watcher) = self.watcher.as_mut() else { return };
        let mut wanted: std::collections::HashMap<PathBuf, bool> =
            self.folders.iter().filter(|f| f.path.is_dir()).map(|f| (f.path.clone(), true)).collect();
        if let Some(file) = &self.file
            && !self.folders.iter().any(|f| file.starts_with(&f.path))
            && let Some(dir) = file.parent()
            && dir.is_dir()
        {
            wanted.insert(dir.to_path_buf(), false);
        }
        watcher.set(wanted);
    }

    fn on_disk_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        // Sidebar: rescan folders where Markdown files or folders changed.
        let relevant = |p: &PathBuf| library::is_text_name(p) || p.is_dir() || !p.exists();
        for ix in 0..self.folders.len() {
            let root = self.folders[ix].path.clone();
            let hit = match &change {
                Change::Everything => true,
                Change::Paths(paths) => paths.iter().any(|p| p.starts_with(&root) && relevant(p)),
            };
            if hit {
                self.rescan(ix, cx);
            }
        }

        // The open file.
        let Some(file) = self.file.clone() else { return };
        let touched = match &change {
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

    /// Compare the open file with what's on disk now, and act on any change
    /// another app made (also when a tab comes back to the front, since only
    /// the active tab's file is watched).
    fn check_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.file.clone() else { return };
        let on_disk = std::fs::read_to_string(&file).ok();
        let editor = self.editor.read(cx).value().to_string();
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match disk::check(on_disk, self.disk_text.as_deref().unwrap_or(""), &editor) {
            DiskAction::Ignore => {}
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
        self.editor.update(cx, |e, cx| {
            e.set_selected_range(range, cx);
            e.replace(with, window, cx);
            e.set_selected_range(cursor..cursor, cx);
        });
        self.sync_preview(cx);
        self.update_dirty(window, cx);
    }

    fn reload_from_disk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(DiskNotice::Changed(text)) = self.disk_notice.take() {
            self.apply_disk_text(text, window, cx);
        }
        cx.notify();
    }

    /// Keep the editor's version; saving will overwrite the one on disk.
    fn keep_my_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(DiskNotice::Changed(text)) = self.disk_notice.take() {
            self.disk_text = Some(text);
        }
        self.update_dirty(window, cx);
        cx.notify();
    }

    /// Close the document (asking about unsaved changes) and show the welcome screen.
    fn close_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |this, window, cx| this.clear_document(window, cx));
    }

    /// Close the document without asking, back to the welcome screen.
    fn clear_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file = None;
        self.disk_text = None;
        self.disk_notice = None;
        self.settings.last_file = None;
        self.save_settings(cx);
        self.plain_text = false;
        self.hide_find(cx);
        self.editor.update(cx, |e, cx| {
            e.set_value("", window, cx);
            e.set_highlighter("markdown", cx);
        });
        self.dirty = false;
        window.set_window_edited(false);
        window.set_window_title("mscribe");
        self.sync_preview(cx);
        self.refresh_watches();
        cx.notify();
    }

    fn render_disk_notice(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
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
                .child(primary),
        )
    }

    /// Send the editor's text to the preview.
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        self.preview.update(cx, |p, cx| p.set_text(&text, cx));
        self.schedule_find_refresh(cx);
    }

    /// The folder links and images in the current document are relative to.
    fn document_dir(&self) -> Option<PathBuf> {
        self.file.as_ref().and_then(|f| f.parent()).map(Path::to_path_buf)
    }

    /// Follow a link clicked in the preview.
    fn follow_link(&mut self, href: &str, window: &mut Window, cx: &mut Context<Self>) {
        let target = links::resolve(href, self.document_dir().as_deref());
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
            LinkTarget::Anchor(anchor) => self.jump_to_anchor(&anchor, window, cx),
            LinkTarget::Markdown { path, anchor } => {
                if self.file.as_ref() == Some(&path) {
                    if let Some(anchor) = anchor {
                        self.jump_to_anchor(&anchor, window, cx);
                    }
                } else {
                    self.pending_anchor = anchor;
                    self.open_path(path, window, cx);
                }
            }
            // The real file (after symlinks) is what gets opened or shown.
            LinkTarget::Text(path) => self.open_path(path, window, cx),
            LinkTarget::File { resolved, risk: FileRisk::Safe, .. } => cx.open_with_system(&resolved),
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
                            cx.open_with_system(&resolved);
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
    fn jump_to_anchor(&mut self, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        let Some(offset) = links::find_heading(&text, anchor) else {
            self.status = Some(Status::error(format!("No heading \u{201c}{anchor}\u{201d} in this document")));
            cx.notify();
            return;
        };
        let end = text[offset..].find('\n').map_or(text.len(), |i| offset + i);
        let cursor = if self.settings.vim_enabled { offset } else { end };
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

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save_then(window, cx, |_, _, _| {});
    }

    /// The save panel for an untitled document closed with `path`: save that
    /// document (whose editor is `doc`) there, going back to its tab if
    /// another was chosen meanwhile. If its tab was closed, or a file was
    /// opened into it (which reuses the editor), it's no longer the untitled
    /// document the panel was for: nothing is saved (security review #6, #8).
    pub(super) fn finish_save_as(
        &mut self,
        doc: EntityId,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(ix) = self.tab_with_editor(doc) else { return };
        if self.tab_file(ix).is_some() {
            self.status = Some(Status::error("Not saved: a file was opened in that tab while the save panel was open"));
            cx.notify();
            return;
        }
        self.activate_tab(ix, window, cx);
        self.file = Some(path);
        self.save_then(window, cx, then);
    }

    /// Save, asking for a location if the document has never been saved,
    /// then run `then` if the save succeeded.
    fn save_then(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(path) = self.file.clone() else {
            let dir = self
                .folders
                .first()
                .map(|f| f.path.clone())
                .unwrap_or_else(|| crate::settings::app_dir().join("../../../Documents"));
            let rx = cx.prompt_for_new_path(&dir, Some("Untitled.md"));
            // The save panel doesn't block the window: remember which
            // document it's for, in case another tab is chosen meanwhile
            // (security review).
            let doc = self.editor.entity_id();
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(path))) = rx.await else { return };
                this.update_in(cx, |this, window, cx| this.finish_save_as(doc, path, window, cx, then)).ok();
            })
            .detach();
            return;
        };
        let text = self.editor.read(cx).value();
        match crate::fsutil::write_atomic(&path, text.as_bytes()) {
            Ok(()) => {
                self.disk_text = Some(text.to_string());
                self.disk_notice = None;
                self.dirty = false;
                window.set_window_edited(false);
                self.status = None;
                self.settings.last_file = Some(path.clone());
                self.save_settings(cx);
                self.refresh_watches();
                // A new file may belong in a sidebar folder.
                for ix in 0..self.folders.len() {
                    if path.starts_with(&self.folders[ix].path) {
                        self.rescan(ix, cx);
                    }
                }
                cx.notify();
                then(self, window, cx);
            }
            Err(err) => {
                self.status = Some(Status::error(format!("Couldn't save {}: {err}", path.display())));
                cx.notify();
            }
        }
    }

    /// Run `then` now if there are no unsaved changes; otherwise ask first
    /// (Save / Don't Save / Cancel).
    fn confirm_discard(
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
                Some("Don't Save") => {
                    this.dirty = false;
                    window.set_window_edited(false);
                    then(this, window, cx);
                }
                Some(l) if l.starts_with("Review") => this.review_before_save(Box::new(then), window, cx),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Ask before the window closes with unsaved changes.
    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(view) = view.upgrade() else { return true };
            if !view.read(cx).any_dirty() {
                return true;
            }
            view.update(cx, |this, cx| {
                this.confirm_discard_all(window, cx, Box::new(|_, window, _| window.remove_window()));
            });
            false
        });
    }

    /// Quit asks about unsaved changes in every window.
    fn quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        cx.defer(windows::quit_all);
    }

    // ---- Layout ----------------------------------------------------------

    /// Rebuild the menu bar so its checkmarks match the settings.
    pub(super) fn refresh_menus(&self, cx: &mut Context<Self>) {
        cx.set_menus(menus::build_menus(&self.settings));
    }

    fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.settings.layout = layout;
        // Search what's now on screen: the source, the rendered text or both.
        self.schedule_find_refresh(cx);
        self.save_settings(cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    fn set_width(&mut self, width: ReadingWidth, cx: &mut Context<Self>) {
        self.settings.width = width;
        self.save_settings(cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// Format > Font > Bigger / Smaller / Actual Size: the document text
    /// size, remembered between launches.
    fn set_text_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.settings.text_size = size;
        self.save_settings(cx);
        cx.notify();
    }

    // ---- Themes ----------------------------------------------------------

    pub(crate) fn set_theme(&mut self, choice: ThemeChoice, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = choice;
        self.save_settings(cx);
        self.apply_theme(window, cx);
    }

    fn apply_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let imported = match &self.settings.theme {
            ThemeChoice::Imported(id) => self.themes.get(id),
            _ => None,
        };
        if let Some(t) = imported {
            let palette = MarkdownPalette::from_terminal(&t.theme, self.settings.raise_contrast);
            match serde_json::from_value::<ThemeConfig>(palette.to_theme_json()) {
                Ok(config) => {
                    let config = Rc::new(config);
                    Theme::update(cx, |theme| theme.apply_config(&config));
                    self.palette = Some(palette);
                    self.apply_text_settings(cx);
                    return;
                }
                Err(err) => self.status = Some(Status::error(format!("Couldn't use theme {}: {err}", t.theme.name))),
            }
        }

        // Built-in Light or Dark.
        self.palette = None;
        let dark = match self.settings.theme {
            ThemeChoice::Dark => true,
            ThemeChoice::Light => false,
            _ => matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark),
        };
        let registry = ThemeRegistry::global(cx);
        let (light, dark_cfg) = (registry.default_light_theme().clone(), registry.default_dark_theme().clone());
        Theme::update(cx, |theme| {
            theme.light_theme = light;
            theme.dark_theme = dark_cfg;
        });
        Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, Some(window), cx);
        // Changing the theme resets its fonts; put ours back.
        self.apply_text_settings(cx);
    }

    pub(crate) fn import_theme(&mut self, _: &ImportTheme, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update_in(cx, |this, window, cx| {
                let (ok, errors) = this.themes.import(&paths);
                this.status = Some(match (ok.len(), errors.first()) {
                    (_, Some(err)) => {
                        Status::error(format!("Imported {} theme(s); {} failed: {err}", ok.len(), errors.len()))
                    }
                    (n, None) => Status::info(format!("Imported {n} theme(s)")),
                });
                if let Some(id) = ok.into_iter().next() {
                    this.set_theme(ThemeChoice::Imported(id), window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- For the Settings window ------------------------------------------

    pub(crate) fn settings(&self) -> &Settings {
        &self.settings
    }

    pub(crate) fn installed_fonts(&self) -> &std::collections::BTreeSet<String> {
        &self.installed_fonts
    }

    /// Imported themes as (id, name), sorted by name.
    pub(crate) fn imported_themes(&self) -> Vec<(String, String)> {
        self.themes.themes.iter().map(|t| (t.id.clone(), t.theme.name.clone())).collect()
    }

    pub(crate) fn remove_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.themes.remove(id);
        if self.settings.theme == ThemeChoice::Imported(id.to_string()) {
            self.set_theme(ThemeChoice::System, window, cx);
        }
        cx.notify();
    }

    /// Change settings from the Settings window, save them, and apply them.
    pub(crate) fn update_settings(
        &mut self,
        change: impl FnOnce(&mut Settings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old_contrast = self.settings.raise_contrast;
        change(&mut self.settings);
        self.save_settings(cx);
        let (numbers, wrap) = (self.settings.show_line_numbers, self.settings.wrap_lines);
        self.editor.update(cx, |e, cx| {
            e.set_line_number(numbers, window, cx);
            e.set_soft_wrap(wrap, window, cx);
        });
        if self.settings.raise_contrast != old_contrast {
            self.apply_theme(window, cx);
        }
        self.apply_text_settings(cx);
        self.refresh_menus(cx);
    }

    /// Resolve the chosen fonts against what's installed and apply them. The
    /// theme's monospace family is what code blocks in the preview use.
    fn apply_text_settings(&mut self, cx: &mut Context<Self>) {
        self.reading_family =
            fonts::resolve(self.settings.reading_font.as_deref(), fonts::SYSTEM_FONT, &self.installed_fonts);
        self.mono_family =
            fonts::resolve(self.settings.mono_font.as_deref(), fonts::DEFAULT_MONO, &self.installed_fonts);
        let mono = self.mono_family.clone();
        Theme::update(cx, |theme| theme.mono_font_family = mono);
        cx.notify();
    }

    /// Save the settings and pass them to the other windows.
    fn save_settings(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = self.settings.save() {
            self.status = Some(Status::error(format!("Couldn't save settings: {err:#}")));
        }
        self.broadcast_settings(cx);
    }

    // ---- Rendering -------------------------------------------------------

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.settings.layout;
        let width = self.settings.width;

        h_flex()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .child(
                Button::new("sidebar")
                    // The sidebar symbol Finder, Mail and Notes use.
                    .icon(gpui_kit::assets::IconName::PanelLeft)
                    .small()
                    .ghost()
                    .tooltip(if self.settings.sidebar_visible {
                        "Hide Sidebar (⌃⌘S)"
                    } else {
                        "Show Sidebar (⌃⌘S)"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(&ToggleSidebar, window, cx))),
            )
            .child(div().flex_1())
            .when(!self.plain_text, |bar| {
                bar.child(
                    ButtonGroup::new("layout")
                        .outline()
                        .small()
                        .child(Button::new("edit").label("Edit").selected(layout == Layout::Edit))
                        .child(Button::new("split").label("Split").selected(layout == Layout::Split))
                        .child(Button::new("read").label("Read").selected(layout == Layout::Read))
                        .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                            let l = match clicks.first() {
                                Some(0) => Layout::Edit,
                                Some(2) => Layout::Read,
                                _ => Layout::Split,
                            };
                            this.set_layout(l, cx);
                        })),
                )
            })
            // Reading width only matters in the Read view.
            .when(!self.plain_text && self.settings.layout == Layout::Read, |bar| {
                bar.child(
                    ButtonGroup::new("width")
                        .outline()
                        .small()
                        .child(Button::new("readable").label("Readable").selected(width == ReadingWidth::Readable))
                        .child(Button::new("wide").label("Wide").selected(width == ReadingWidth::Wide))
                        .child(Button::new("full").label("Full").selected(width == ReadingWidth::Full))
                        .on_click(cx.listener(|this, clicks: &Vec<usize>, _, cx| {
                            let w = match clicks.first() {
                                Some(1) => ReadingWidth::Wide,
                                Some(2) => ReadingWidth::Full,
                                _ => ReadingWidth::Readable,
                            };
                            this.set_width(w, cx);
                        })),
                )
            })
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let base = self.document_dir();
        let tooltip_base = base.clone();
        // Images may come only from the document's folder and the sidebar folders.
        let image_roots: Vec<PathBuf> =
            base.iter().cloned().chain(self.folders.iter().map(|f| f.path.clone())).collect();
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
                    .image_source(move |uri| match links::image_decision(uri.as_ref(), base.as_deref(), &image_roots) {
                        links::ImageDecision::Local(path) => ImageSource::from(path),
                        links::ImageDecision::Data => ImageSource::from(uri.clone()),
                        // Web images and anything outside the allowed folders
                        // show nothing, whatever GPUI could fetch.
                        links::ImageDecision::Blocked => {
                            ImageSource::from(PathBuf::from("/nonexistent/mscribe-image-blocked"))
                        }
                    })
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
                        let info = format!(
                            "{} columns · {} rows · scroll sideways if cut off",
                            table.headers.len(),
                            table.rows.len()
                        );
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_xs().text_color(muted).child(info))
                            .child(
                                Button::new("pop-out")
                                    .label("Open in Window ↗")
                                    .xsmall()
                                    .outline()
                                    .on_click(move |_, _, cx| crate::table_window::open(table.clone(), cx)),
                            )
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
                    .child("Pick a file in the sidebar, open one with ⌘O, or add a folder with ⇧⌘O."),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("welcome-add")
                            .label("Add Folder…")
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.add_folder(&AddFolder, window, cx))),
                    )
                    .child(
                        Button::new("welcome-open")
                            .label("Open File…")
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| this.open_file(&OpenFile, window, cx))),
                    ),
            )
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.settings.sidebar_visible = !self.settings.sidebar_visible;
        self.save_settings(cx);
        self.refresh_menus(cx);
        cx.notify();
    }
}

impl Focusable for MainWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MainWindow {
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
            .child(
                Editor::new(&self.editor)
                    .h_full()
                    .bordered(false)
                    .font_family(self.mono_family.clone())
                    // Code reads best a little smaller than prose.
                    .text_size(px(self.settings.text_size * 0.875))
                    .line_height(relative(self.settings.editor_line_height)),
            );
        let body: AnyElement = if self.file.is_none() && !self.dirty {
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
        // The tab bar, then the find bar, above the document.
        let tab_bar = self.render_tab_bar(cx);
        let find_bar = self.render_find_bar(cx);
        let body: AnyElement = if tab_bar.is_some() || find_bar.is_some() {
            v_flex()
                .size_full()
                .children(tab_bar)
                .children(find_bar)
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element()
        } else {
            body
        };

        let file_label = match &self.file {
            Some(p) => p.display().to_string(),
            None => "Untitled".into(),
        };
        let vim_status = self.vim_status();
        let editor_shown =
            (self.file.is_some() || self.dirty) && (self.plain_text || self.settings.layout != Layout::Read);
        let theme_note = self.palette.as_ref().filter(|p| p.original_text_contrast < 4.5).map(|p| {
            if p.text_brightened {
                format!("{}: dim text ({:.1}:1) brightened", p.name, p.original_text_contrast)
            } else {
                format!("{}: dim text ({:.1}:1)", p.name, p.original_text_contrast)
            }
        });

        let review = self.render_review(cx);
        v_flex()
            .id("main")
            .relative()
            .key_context("MscribeWindow")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::add_folder))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::import_theme))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::find))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::compare_with_saved))
            .on_action(cx.listener(Self::find_and_replace))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_previous))
            .on_action(cx.listener(Self::use_selection_for_find))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(|this, _: &ShowEdit, _, cx| this.set_layout(Layout::Edit, cx)))
            .on_action(cx.listener(|this, _: &ShowSplit, _, cx| this.set_layout(Layout::Split, cx)))
            .on_action(cx.listener(|this, _: &ShowRead, _, cx| this.set_layout(Layout::Read, cx)))
            .on_action(cx.listener(|this, _: &ToggleVimHistory, _, cx| {
                let on = !this.settings.remember_vim_history;
                this.set_remember_vim_history(on, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSyncScrolling, _, cx| {
                let on = !this.settings.sync_scrolling;
                this.set_sync_scrolling(on, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVim, _, cx| {
                let on = !this.settings.vim_enabled;
                this.set_vim_enabled(on, cx);
            }))
            .on_action(cx.listener(|this, _: &WidthReadable, _, cx| this.set_width(ReadingWidth::Readable, cx)))
            .on_action(cx.listener(|this, _: &WidthWide, _, cx| this.set_width(ReadingWidth::Wide, cx)))
            .on_action(cx.listener(|this, _: &WidthFull, _, cx| this.set_width(ReadingWidth::Full, cx)))
            .on_action(cx.listener(|this, _: &Bigger, _, cx| {
                let size = fonts::step_size(this.settings.text_size, true);
                this.set_text_size(size, cx);
            }))
            .on_action(cx.listener(|this, _: &Smaller, _, cx| {
                let size = fonts::step_size(this.settings.text_size, false);
                this.set_text_size(size, cx);
            }))
            .on_action(cx.listener(|this, _: &ActualSize, _, cx| {
                let size = this.settings.base_text_size;
                this.set_text_size(size, cx);
            }))
            // Close asks about unsaved changes first (the window menu's other
            // windows just close).
            .on_action(cx.listener(|this, _: &DuplicateDocument, window, cx| this.duplicate_document(window, cx)))
            .on_action(cx.listener(|this, _: &RenameDocument, window, cx| this.rename_document(window, cx)))
            .on_action(cx.listener(|this, _: &MoveDocument, window, cx| this.move_document(window, cx)))
            .on_action(cx.listener(|this, _: &ShowDocumentInFinder, _, cx| {
                if let Some(file) = &this.file {
                    cx.reveal_path(file);
                }
            }))
            .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
                this.confirm_discard_all(window, cx, Box::new(|_, window, _| window.remove_window()));
            }))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_tab_action))
            .on_action(cx.listener(Self::show_next_tab))
            .on_action(cx.listener(Self::show_previous_tab))
            .on_action(cx.listener(Self::move_tab_to_new_window))
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_toolbar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .when(self.settings.sidebar_visible, |d| d.child(self.render_sidebar(cx)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .children(self.render_disk_notice(cx))
                            .child(div().flex_1().min_h_0().child(body)),
                    ),
            )
            .child(
                h_flex()
                    .gap_4()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().status_bar)
                    .text_color(cx.theme().muted_foreground)
                    .children(vim_status.map(|status| {
                        let fg = cx.theme().foreground;
                        let caret = cx.theme().caret;
                        let line = h_flex().font_family("Menlo").text_color(fg).child(status.text);
                        // On the command line, draw a block cursor at the editing point.
                        let line = match status.command_line_after {
                            Some(after) => {
                                let mut chars = after.chars();
                                let under: String = chars.next().map(String::from).unwrap_or_else(|| " ".into());
                                let rest: String = chars.collect();
                                line.child(div().bg(caret).text_color(cx.theme().background).child(under)).child(rest)
                            }
                            None => line,
                        };
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .px_1p5()
                                    .rounded_sm()
                                    .bg(cx.theme().primary)
                                    .text_color(cx.theme().primary_foreground)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(status.mode),
                            )
                            .child(line)
                    }))
                    .child(div().truncate().child(file_label))
                    .when(self.dirty, |d| d.child("Edited"))
                    // Where the cursor is, while the editor is on screen.
                    .when(editor_shown, |d| {
                        let (line, col, _) = self.cursor_line_col(cx);
                        d.child(div().text_color(cx.theme().muted_foreground).child(format!("Ln {line}, Col {col}")))
                    })
                    .child(div().flex_1())
                    .children(self.status.clone().map(|s| {
                        // Red only for errors; information in the status bar's normal muted text.
                        let color = if s.error { cx.theme().danger } else { cx.theme().muted_foreground };
                        div().text_color(color).child(s.text)
                    }))
                    .children(theme_note),
            )
            // Over everything else.
            .children(review)
    }
}

/// A status-bar message. Errors show in red; information doesn't, so a
/// routine notice ("Imported 1 theme") never looks like a failure.
#[derive(Clone)]
pub(crate) struct Status {
    text: SharedString,
    error: bool,
}

impl Status {
    /// Hidden characters in file names are made visible, as in dialogs.
    pub(crate) fn info(text: impl AsRef<str>) -> Self {
        Self { text: links::display_safe(text.as_ref()).into(), error: false }
    }

    pub(crate) fn error(text: impl AsRef<str>) -> Self {
        Self { text: links::display_safe(text.as_ref()).into(), error: true }
    }
}

/// The syntax highlighting language for a file, by name or extension. All
/// 35 of GPUI Kit's grammars are built in; anything else is plain text.
fn editor_language(path: &Path) -> &'static str {
    if library::is_markdown(path) {
        return "markdown";
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match name {
        "Makefile" | "makefile" | "GNUmakefile" => return "make",
        "CMakeLists.txt" => return "cmake",
        _ => {}
    }
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("rs") => "rust",
        Some("py" | "pyw") => "python",
        Some("js" | "mjs" | "cjs" | "jsx") => "javascript",
        Some("ts" | "mts" | "cts") => "typescript",
        Some("tsx") => "tsx",
        Some("json" | "jsonc" | "json5") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("toml") => "toml",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("c" | "h") => "c",
        Some("cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx") => "cpp",
        Some("cs") => "csharp",
        Some("go") => "go",
        Some("java") => "java",
        Some("kt" | "kts") => "kotlin",
        Some("swift") => "swift",
        Some("scala" | "sc") => "scala",
        Some("rb") => "ruby",
        Some("php") => "php",
        Some("lua") => "lua",
        Some("zig") => "zig",
        Some("sql") => "sql",
        Some("html" | "htm" | "xhtml") => "html",
        Some("css" | "scss") => "css",
        Some("graphql" | "gql") => "graphql",
        Some("proto") => "proto",
        Some("diff" | "patch") => "diff",
        Some("ex" | "exs") => "elixir",
        Some("erb") => "erb",
        Some("ejs") => "ejs",
        Some("svelte") => "svelte",
        Some("astro") => "astro",
        Some("mk") => "make",
        _ => "text",
    }
}

#[cfg(test)]
mod language_tests {
    // Explicit imports: `super::*` would bring in gpui_kit's `test` macro.
    use super::editor_language;
    use std::path::Path;

    #[test]
    fn files_get_their_language() {
        for (name, lang) in [
            ("notes.md", "markdown"),
            ("main.rs", "rust"),
            ("app.py", "python"),
            ("index.TSX", "tsx"),
            ("server.mjs", "javascript"),
            ("config.yml", "yaml"),
            ("Cargo.toml", "toml"),
            ("build.zsh", "bash"),
            ("vector.hpp", "cpp"),
            ("query.sql", "sql"),
            ("Makefile", "make"),
            ("CMakeLists.txt", "cmake"),
            ("LICENSE", "text"),
            ("notes.txt", "text"),
        ] {
            assert_eq!(editor_language(Path::new(name)), lang, "{name}");
        }
    }
}
