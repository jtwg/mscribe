//! The main mscribe window: folder sidebar, editor, live preview.

mod vim_adapter;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::base::{Selectable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::input::{
    Copy, Cut, Editor, EditorState, InputEvent, Paste, RangeDecorationCollection, Redo, SelectAll, Undo,
};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::text::{TableData, TextView, TextViewState, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry, h_resizable,
    resizable_panel,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::disk::{self, DiskAction};
use crate::library::{self, Node, NodeKind};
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
        ToggleEditRead,
        Wider,
        Narrower,
        WidthReadable,
        WidthWide,
        WidthFull,
        ToggleVim,
        ToggleVimHistory,
        Quit,
    ]
);

/// The menu bar, with checkmarks reflecting the current settings.
pub fn build_menus(settings: &Settings) -> Vec<Menu> {
    let check = |name: &str, action: Box<dyn Action>, on: bool| {
        MenuItem::Action { name: name.to_string().into(), action, os_action: None, checked: on, disabled: false }
    };
    let layout = settings.layout;
    let width = settings.width;
    vec![
        Menu::new("mscribe").items([MenuItem::action("Quit mscribe", Quit)]),
        Menu::new("File").items([
            MenuItem::action("Open…", OpenFile),
            MenuItem::action("Add Folder…", AddFolder),
            MenuItem::separator(),
            MenuItem::action("Save", Save),
            MenuItem::separator(),
            MenuItem::action("Import Terminal Theme…", ImportTheme),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", Undo),
            MenuItem::action("Redo", Redo),
            MenuItem::separator(),
            MenuItem::action("Cut", Cut),
            MenuItem::action("Copy", Copy),
            MenuItem::action("Paste", Paste),
            MenuItem::action("Select All", SelectAll),
        ]),
        Menu::new("View").items([
            check("Edit", Box::new(ShowEdit), layout == Layout::Edit),
            check("Split", Box::new(ShowSplit), layout == Layout::Split),
            check("Read", Box::new(ShowRead), layout == Layout::Read),
            MenuItem::action("Toggle Edit / Read", ToggleEditRead),
            MenuItem::separator(),
            check("Readable Width", Box::new(WidthReadable), width == ReadingWidth::Readable),
            check("Wide", Box::new(WidthWide), width == ReadingWidth::Wide),
            check("Full Width", Box::new(WidthFull), width == ReadingWidth::Full),
            MenuItem::action("Wider", Wider),
            MenuItem::action("Narrower", Narrower),
            MenuItem::separator(),
            check("Show Folders", Box::new(ToggleSidebar), settings.sidebar_visible),
            check("Vim Mode", Box::new(ToggleVim), settings.vim_enabled),
            check("Remember Vim History", Box::new(ToggleVimHistory), settings.remember_vim_history),
        ]),
    ]
}

impl ReadingWidth {
    fn max(self) -> Option<Pixels> {
        match self {
            ReadingWidth::Readable => Some(px(720.)),
            ReadingWidth::Wide => Some(px(1120.)),
            ReadingWidth::Full => None,
        }
    }
}

/// A folder in the sidebar and its scanned contents.
struct Folder {
    path: PathBuf,
    /// `None` while the first scan is running.
    tree: Option<Node>,
}

/// Something another app did to the open file.
enum DiskNotice {
    /// Changed on disk while there were unsaved edits; holds the disk text.
    Changed(String),
    Deleted,
}

/// One visible row of the sidebar tree.
struct Row {
    depth: usize,
    name: String,
    path: PathBuf,
    kind: NodeKind,
    is_root: bool,
    expanded: bool,
    count: usize,
    /// A muted, unclickable line in place of an entry, such as for a folder with nothing to list.
    note: Option<&'static str>,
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
    /// A short message for the status bar, e.g. a save error.
    status: Option<SharedString>,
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
    subscriptions: Vec<Subscription>,
}

impl MainWindow {
    /// `open` is a file given on the command line (`mscribe notes.md`),
    /// opened in place of the last file from the previous session.
    pub fn new(open: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = Settings::load();
        let editor = cx.new(|cx| EditorState::new(window, cx).language("markdown").soft_wrap(true));
        let preview = cx.new(|cx| TextViewState::markdown("", cx));
        let mut subs = vec![cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::Change = event {
                this.sync_preview(cx);
                this.update_dirty(window, cx);
            }
        })];
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.theme == ThemeChoice::System {
                this.apply_theme(window, cx);
            }
        }));

        let expanded = settings.folders.iter().cloned().collect();
        let folders = settings.folders.iter().map(|p| Folder { path: p.clone(), tree: None }).collect();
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
            subscriptions: subs,
        };
        this.install_vim(window, cx);
        this.refresh_menus(cx);
        this.start_watching(window, cx);
        for ix in 0..this.folders.len() {
            this.rescan(ix, cx);
        }
        this.apply_theme(window, cx);
        if let Some(path) = open.or_else(|| this.settings.last_file.clone()).filter(|p| p.exists()) {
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
            self.expanded.insert(path.clone());
            self.settings.folders.push(path.clone());
            self.folders.push(Folder { path, tree: None });
            self.rescan(self.folders.len() - 1, cx);
        }
        self.save_settings();
        self.refresh_watches();
        cx.notify();
    }

    fn remove_folder(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.folders.retain(|f| f.path != path);
        self.settings.folders.retain(|p| p != path);
        self.save_settings();
        self.refresh_watches();
        cx.notify();
    }

    /// Scan a folder on a background thread.
    fn rescan(&mut self, ix: usize, cx: &mut Context<Self>) {
        let path = self.folders[ix].path.clone();
        let scan_path = path.clone();
        let task = cx.background_executor().spawn(async move { library::scan(&scan_path) });
        cx.spawn(async move |this, cx| {
            let tree = task.await;
            this.update(cx, |this, cx| {
                if let Some(folder) = this.folders.iter_mut().find(|f| f.path == path) {
                    folder.tree = Some(tree);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn rows(&self) -> Vec<Row> {
        fn walk(node: &Node, depth: usize, expanded: &HashSet<PathBuf>, out: &mut Vec<Row>) {
            for child in &node.children {
                let is_open = expanded.contains(&child.path);
                out.push(Row {
                    depth,
                    name: child.name.clone(),
                    path: child.path.clone(),
                    kind: child.kind.clone(),
                    is_root: false,
                    expanded: is_open,
                    count: child.file_count(),
                    note: None,
                });
                if child.kind == NodeKind::Folder && is_open {
                    walk(child, depth + 1, expanded, out);
                }
            }
        }
        let mut rows = Vec::new();
        for folder in &self.folders {
            let is_open = self.expanded.contains(&folder.path);
            rows.push(Row {
                depth: 0,
                name: folder
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| folder.path.display().to_string()),
                path: folder.path.clone(),
                kind: NodeKind::Folder,
                is_root: true,
                expanded: is_open,
                count: folder.tree.as_ref().map(Node::file_count).unwrap_or(0),
                note: None,
            });
            // A missing folder says so whether or not it is expanded.
            let missing = !folder.path.is_dir();
            if is_open || missing {
                let note = match &folder.tree {
                    _ if missing => Some("Folder not found. It may have been moved, renamed or deleted."),
                    None => Some("Scanning…"),
                    Some(tree) if tree.children.is_empty() => Some("No Markdown files"),
                    Some(tree) => {
                        walk(tree, 1, &self.expanded, &mut rows);
                        None
                    }
                };
                if let Some(note) = note {
                    rows.push(Row {
                        depth: 1,
                        name: String::new(),
                        path: folder.path.clone(),
                        kind: NodeKind::File,
                        is_root: false,
                        expanded: false,
                        count: 0,
                        note: Some(note),
                    });
                }
            }
        }
        rows
    }

    fn click_row(&mut self, path: PathBuf, kind: NodeKind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            NodeKind::Folder => {
                if !self.expanded.remove(&path) {
                    self.expanded.insert(path);
                }
                cx.notify();
            }
            NodeKind::File => self.open_path(path, window, cx),
        }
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
        }).detach();
    }

    /// Open `path`, first asking about unsaved changes.
    pub(crate) fn open_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.file.as_ref() == Some(&path) {
            return;
        }
        self.confirm_discard(window, cx, move |this, window, cx| this.load_file(path, window, cx));
    }

    fn load_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                self.editor.update(cx, |e, cx| e.set_value(text, window, cx));
                // A new document starts in Normal mode; command history carries over.
                let (ex, search) = (std::mem::take(&mut self.vim.ex_history), std::mem::take(&mut self.vim.search_history));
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
                self.save_settings();
                self.refresh_watches();
                self.sync_preview(cx);
                self.preview_scroll.set_offset(point(px(0.), px(0.)));
                if let Some(anchor) = self.pending_anchor.take() {
                    self.jump_to_anchor(&anchor, window, cx);
                }
            }
            Err(err) => {
                self.pending_anchor = None;
                self.status = Some(links::display_safe(&format!("Couldn't open {}: {err}", path.display())).into());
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
        let relevant = |p: &PathBuf| library::is_markdown(p) || p.is_dir() || !p.exists();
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
        if !touched {
            return;
        }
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
                self.status = Some(links::display_safe(&format!("Reloaded \u{201c}{name}\u{201d}: it was changed by another app")).into());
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
        self.confirm_discard(window, cx, |this, window, cx| {
            this.file = None;
            this.disk_text = None;
            this.disk_notice = None;
            this.settings.last_file = None;
            this.save_settings();
            this.editor.update(cx, |e, cx| e.set_value("", window, cx));
            this.dirty = false;
            window.set_window_edited(false);
            window.set_window_title("mscribe");
            this.sync_preview(cx);
            this.refresh_watches();
            cx.notify();
        });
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
                .child(secondary)
                .child(primary),
        )
    }

    /// Send the editor's text to the preview.
    fn sync_preview(&mut self, cx: &mut Context<Self>) {
        let text = self.editor.read(cx).value();
        self.preview.update(cx, |p, cx| p.set_text(&text, cx));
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
            LinkTarget::File { resolved, risk: FileRisk::Safe, .. } => cx.open_with_system(&resolved),
            LinkTarget::File { path, resolved, risk: FileRisk::Ask } => {
                let name = Self::file_name_safe(&path);
                let detail = format!("{}\n\nIt will open in its default app.", Self::target_text(&path, &resolved));
                self.confirm_link(&format!("Open \u{201c}{name}\u{201d}?"), &detail, "Open", window, cx, move |this, cx| {
                    // The dialog may have been open a while: the file could have
                    // been swapped (for a symlink to something dangerous) since
                    // the click. Open it only if it's still exactly what was shown.
                    let (risk_now, resolved_now) = links::file_risk(&path);
                    if risk_now == FileRisk::Ask && resolved_now == resolved {
                        cx.open_with_system(&resolved);
                    } else {
                        this.status = Some(
                            links::display_safe(&format!(
                                "Not opened: \u{201c}{}\u{201d} changed after you clicked the link",
                                path.display()
                            ))
                            .into(),
                        );
                        cx.notify();
                    }
                });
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
                let detail = format!("{}\n\n{why} You can show it in Finder instead.", Self::target_text(&path, &resolved));
                self.confirm_link(&title, &detail, "Show in Finder", window, cx, move |_, cx| cx.reveal_path(&resolved));
            }
            LinkTarget::Missing(path) => {
                self.status = Some(links::display_safe(&format!("Link target not found: {}", path.display())).into());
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
            self.status = Some(links::display_safe(&format!("No heading \u{201c}{anchor}\u{201d} in this document")).into());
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
        let revealed = self.preview.update(cx, |p, cx| {
            match p.rendered_text().range_for_source(source.clone()) {
                Some(range) => p.reveal_range(range, cx).is_ok(),
                None => false,
            }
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
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(Some(path))) = rx.await else { return };
                this.update_in(cx, |this, window, cx| {
                    this.file = Some(path);
                    this.save_then(window, cx, then);
                })
                .ok();
            }).detach();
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
                self.save_settings();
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
                self.status = Some(links::display_safe(&format!("Couldn't save {}: {err}", path.display())).into());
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
        let rx = window.prompt(
            PromptLevel::Warning,
            &format!("Save changes to \u{201c}{name}\u{201d}?"),
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(answer) = rx.await else { return };
            this.update_in(cx, |this, window, cx| match answer {
                0 => this.save_then(window, cx, then),
                1 => {
                    this.dirty = false;
                    window.set_window_edited(false);
                    then(this, window, cx);
                }
                _ => {}
            })
            .ok();
        }).detach();
    }

    /// Ask before the window closes with unsaved changes.
    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(view) = view.upgrade() else { return true };
            if !view.read(cx).dirty {
                return true;
            }
            view.update(cx, |this, cx| {
                this.confirm_discard(window, cx, |_, window, _| window.remove_window());
            });
            false
        });
    }

    fn quit(&mut self, _: &Quit, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_discard(window, cx, |_, _, cx| cx.quit());
    }

    // ---- Layout ----------------------------------------------------------

    /// Rebuild the menu bar so its checkmarks match the settings.
    pub(super) fn refresh_menus(&self, cx: &mut Context<Self>) {
        cx.set_menus(build_menus(&self.settings));
    }

    fn set_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.settings.layout = layout;
        self.save_settings();
        self.refresh_menus(cx);
        cx.notify();
    }

    fn set_width(&mut self, width: ReadingWidth, cx: &mut Context<Self>) {
        self.settings.width = width;
        self.save_settings();
        self.refresh_menus(cx);
        cx.notify();
    }

    fn step_width(&mut self, wider: bool, cx: &mut Context<Self>) {
        use ReadingWidth::*;
        let order = [Readable, Wide, Full];
        let ix = order.iter().position(|w| *w == self.settings.width).unwrap_or(0);
        let next = if wider { order[(ix + 1).min(2)] } else { order[ix.saturating_sub(1)] };
        self.set_width(next, cx);
    }

    // ---- Themes ----------------------------------------------------------

    fn set_theme(&mut self, choice: ThemeChoice, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme = choice;
        self.save_settings();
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
                    cx.notify();
                    return;
                }
                Err(err) => self.status = Some(links::display_safe(&format!("Couldn't use theme {}: {err}", t.theme.name)).into()),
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
        cx.notify();
    }

    fn import_theme(&mut self, _: &ImportTheme, window: &mut Window, cx: &mut Context<Self>) {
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
                    (_, Some(err)) => format!("Imported {} theme(s); {} failed: {err}", ok.len(), errors.len()).into(),
                    (n, None) => format!("Imported {n} theme(s)").into(),
                });
                if let Some(id) = ok.into_iter().next() {
                    this.set_theme(ThemeChoice::Imported(id), window, cx);
                }
                cx.notify();
            })
            .ok();
        }).detach();
    }

    fn theme_label(&self) -> SharedString {
        match (&self.settings.theme, &self.palette) {
            (_, Some(p)) => p.name.clone().into(),
            (ThemeChoice::Light, _) => "Light".into(),
            (ThemeChoice::Dark, _) => "Dark".into(),
            _ => "System".into(),
        }
    }

    fn save_settings(&mut self) {
        if let Err(err) = self.settings.save() {
            self.status = Some(format!("Couldn't save settings: {err:#}").into());
        }
    }

    // ---- Rendering -------------------------------------------------------

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (fg, muted, active_bg, hover_bg) =
            (theme.sidebar_foreground, theme.muted_foreground, theme.sidebar_accent, theme.secondary_hover);
        let current = self.file.clone();
        let home = std::env::var_os("HOME").map(PathBuf::from);

        let rows = self.rows().into_iter().enumerate().map(|(ix, row)| {
            if let Some(note) = row.note {
                return div()
                    .pl(px(8. + row.depth as f32 * 14. + 16.))
                    .pr_2()
                    .py(px(3.))
                    .text_xs()
                    .italic()
                    .text_color(muted)
                    .child(note)
                    .into_any_element();
            }
            let is_current = current.as_ref() == Some(&row.path);
            let (path, kind) = (row.path.clone(), row.kind.clone());
            let chevron = match (&row.kind, row.expanded) {
                (NodeKind::Folder, true) => "▾",
                (NodeKind::Folder, false) => "▸",
                (NodeKind::File, _) => "",
            };
            let subtitle = row.is_root.then(|| match &home {
                Some(h) if row.path.starts_with(h) => {
                    format!("~/{}", row.path.strip_prefix(h).unwrap().display())
                }
                _ => row.path.display().to_string(),
            });
            let remove_path = row.path.clone();
            let copy_path = row.path.display().to_string();
            h_flex()
                .id(("row", ix))
                .w_full()
                .gap_1()
                .pl(px(8. + row.depth as f32 * 14.))
                .pr_2()
                .py(px(3.))
                .rounded_md()
                .when(row.is_root, |d| d.mt_2())
                .when(is_current, |d| d.bg(active_bg))
                .when(!is_current, |d| d.hover(|s| s.bg(hover_bg)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.click_row(path.clone(), kind.clone(), window, cx)))
                .context_menu(move |menu, _, _| {
                    let copy_path = copy_path.clone();
                    menu.item(PopupMenuItem::new("Copy Path").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_path.clone()));
                    }))
                })
                .child(div().w(px(12.)).text_xs().text_color(muted).child(chevron))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_sm()
                                .truncate()
                                .when(row.is_root, |d| d.font_weight(FontWeight::SEMIBOLD))
                                .child(row.name.clone()),
                        )
                        .children(subtitle.map(|s| div().text_xs().text_color(muted).truncate().child(s))),
                )
                .when(row.kind == NodeKind::Folder && (!row.expanded || row.is_root), |d| {
                    d.child(div().text_xs().text_color(muted).child(row.count.to_string()))
                })
                .when(row.is_root, |d| {
                    d.child(
                        Button::new(("remove", ix))
                            .label("×")
                            .xsmall()
                            .ghost()
                            .tooltip("Remove from sidebar (files are not touched)")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.remove_folder(&remove_path, cx);
                            })),
                    )
                })
                .into_any_element()
        });

        v_flex()
            .h_full()
            .w(px(272.))
            .flex_none()
            .bg(theme.sidebar)
            .text_color(fg)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(
                h_flex()
                    .px_4()
                    .pt_3()
                    .justify_between()
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(muted).child("FOLDERS"))
                    .child(
                        Button::new("add-folder-icon")
                            .label("+")
                            .xsmall()
                            .ghost()
                            .tooltip("Add Folder… (⇧⌘O)")
                            .on_click(cx.listener(|this, _, window, cx| this.add_folder(&AddFolder, window, cx))),
                    ),
            )
            .child(
                div()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_2()
                    .pb_2()
                    .children(rows)
                    .when(self.folders.is_empty(), |d| {
                        d.child(
                            div()
                                .p_3()
                                .text_sm()
                                .text_color(muted)
                                .child("Add any folder on your Mac. mscribe shows the Markdown files inside it and never moves or copies them."),
                        )
                    }),
            )
            .child(
                div().p_3().border_t_1().border_color(theme.sidebar_border).child(
                    Button::new("add-folder")
                        .label("Add Folder…")
                        .small()
                        .outline()
                        .w_full()
                        .on_click(cx.listener(|this, _, window, cx| this.add_folder(&AddFolder, window, cx))),
                ),
            )
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.settings.layout;
        let width = self.settings.width;
        let view = cx.entity().downgrade();
        let choice = self.settings.theme.clone();
        let imported: Vec<(String, String)> =
            self.themes.themes.iter().map(|t| (t.id.clone(), t.theme.name.clone())).collect();
        let raise = self.settings.raise_contrast;

        h_flex()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().title_bar)
            .child(
                Button::new("sidebar")
                    .label("☰")
                    .small()
                    .ghost()
                    .tooltip("Show or hide folders (⌃⌘S)")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(&ToggleSidebar, window, cx))),
            )
            .child(div().flex_1())
            .child(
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
            .child(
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
            .child(
                Button::new("theme")
                    .label(format!("Theme: {} ▾", self.theme_label()))
                    .small()
                    .outline()
                    .dropdown_menu(move |mut menu, _, _| {
                        let item = |label: String, checked: bool, pick: ThemeChoice| {
                            let view = view.clone();
                            PopupMenuItem::new(label).checked(checked).on_click(move |_, window, cx| {
                                let pick = pick.clone();
                                view.update(cx, |this, cx| this.set_theme(pick, window, cx)).ok();
                            })
                        };
                        menu = menu
                            .item(item("Match System".into(), choice == ThemeChoice::System, ThemeChoice::System))
                            .item(item("Light".into(), choice == ThemeChoice::Light, ThemeChoice::Light))
                            .item(item("Dark".into(), choice == ThemeChoice::Dark, ThemeChoice::Dark));
                        if !imported.is_empty() {
                            menu = menu.separator().label("Imported");
                            for (id, name) in &imported {
                                let checked = choice == ThemeChoice::Imported(id.clone());
                                menu = menu.item(item(name.clone(), checked, ThemeChoice::Imported(id.clone())));
                            }
                        }
                        let view_contrast = view.clone();
                        let view_import = view.clone();
                        menu.separator()
                            .item(PopupMenuItem::new("Brighten Dim Theme Text").checked(raise).on_click(
                                move |_, window, cx| {
                                    view_contrast
                                        .update(cx, |this, cx| {
                                            this.settings.raise_contrast = !this.settings.raise_contrast;
                                            this.save_settings();
                                            this.apply_theme(window, cx);
                                        })
                                        .ok();
                                },
                            ))
                            .item(PopupMenuItem::new("Import Terminal Theme…").on_click(move |_, window, cx| {
                                view_import.update(cx, |this, cx| this.import_theme(&ImportTheme, window, cx)).ok();
                            }))
                    }),
            )
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        let base = self.document_dir();
        let tooltip_base = base.clone();
        // Images may come only from the document's folder and the sidebar folders.
        let image_roots: Vec<PathBuf> = base.iter().cloned().chain(self.folders.iter().map(|f| f.path.clone())).collect();
        let scroll = self.preview_scroll.clone();
        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);
        let muted = cx.theme().muted_foreground;

        let column = div()
            .w_full()
            .mx_auto()
            .px_10()
            .py_8()
            .when_some(self.settings.width.max(), |d, w| d.max_w(w))
            .child(
                TextView::new(&self.preview)
                    .style(TextViewStyle::default().table(table))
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
                        links::ImageDecision::Blocked => ImageSource::from(PathBuf::from("/nonexistent/mscribe-image-blocked")),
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

        div().id("preview-scroll").size_full().overflow_y_scroll().track_scroll(&self.preview_scroll).child(column)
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
        self.save_settings();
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
            .child(Editor::new(&self.editor).h_full().bordered(false));
        let body: AnyElement = if self.file.is_none() && !self.dirty {
            self.render_welcome(cx).into_any_element()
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

        let file_label = match &self.file {
            Some(p) => p.display().to_string(),
            None => "Untitled".into(),
        };
        let vim_status = self.vim_status();
        let theme_note = self.palette.as_ref().filter(|p| p.original_text_contrast < 4.5).map(|p| {
            if p.text_brightened {
                format!("{}: dim text ({:.1}:1) brightened", p.name, p.original_text_contrast)
            } else {
                format!("{}: dim text ({:.1}:1)", p.name, p.original_text_contrast)
            }
        });

        v_flex()
            .id("main")
            .key_context("MscribeWindow")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::add_folder))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::import_theme))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(|this, _: &ShowEdit, _, cx| this.set_layout(Layout::Edit, cx)))
            .on_action(cx.listener(|this, _: &ShowSplit, _, cx| this.set_layout(Layout::Split, cx)))
            .on_action(cx.listener(|this, _: &ShowRead, _, cx| this.set_layout(Layout::Read, cx)))
            .on_action(cx.listener(|this, _: &ToggleEditRead, _, cx| {
                let next = if this.settings.layout == Layout::Edit { Layout::Read } else { Layout::Edit };
                this.set_layout(next, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVimHistory, _, cx| {
                let on = !this.settings.remember_vim_history;
                this.set_remember_vim_history(on, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVim, _, cx| {
                let on = !this.settings.vim_enabled;
                this.set_vim_enabled(on, cx);
            }))
            .on_action(cx.listener(|this, _: &WidthReadable, _, cx| this.set_width(ReadingWidth::Readable, cx)))
            .on_action(cx.listener(|this, _: &WidthWide, _, cx| this.set_width(ReadingWidth::Wide, cx)))
            .on_action(cx.listener(|this, _: &WidthFull, _, cx| this.set_width(ReadingWidth::Full, cx)))
            .on_action(cx.listener(|this, _: &Wider, _, cx| this.step_width(true, cx)))
            .on_action(cx.listener(|this, _: &Narrower, _, cx| this.step_width(false, cx)))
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
                                line.child(div().bg(caret).text_color(cx.theme().background).child(under))
                                    .child(rest)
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
                    .child(div().flex_1())
                    .children(self.status.clone().map(|s| div().text_color(cx.theme().danger).child(s)))
                    .children(theme_note),
            )
    }
}
