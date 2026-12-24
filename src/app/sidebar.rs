//! The folder sidebar: the tree of text files in the user's folders, notes
//! for empty or missing folders, and the right-click menu (new, copy path,
//! duplicate, rename, show in Finder, move to Trash).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;

use crate::app::Status;
use gpui_kit::base::{Selectable as _, h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{AddFolder, MainWindow};

/// How many items a folder's count before Move to Trash goes up to.
const TRASH_COUNT_LIMIT: u64 = 100_000;
use crate::library::{Node, NodeKind};
use crate::links;

/// One visible line of the sidebar.
pub(super) struct Row {
    depth: usize,
    name: String,
    path: PathBuf,
    kind: NodeKind,
    is_root: bool,
    expanded: bool,
    /// Text files directly in a folder, once it's been read.
    count: Option<usize>,
    /// A muted line in place of an entry (an empty or missing folder).
    note: Option<&'static str>,
}

/// A row being renamed in place.
pub(super) struct Rename {
    path: PathBuf,
    input: Entity<InputState>,
    _subscription: Subscription,
}

/// What "Copy Path" and friends act on.
#[derive(Clone)]
struct Target {
    path: PathBuf,
    kind: NodeKind,
    is_root: bool,
}

/// The sidebar's width.
/// The sidebar's width unless dragged, and the narrowest and widest it can
/// be dragged to (the documents always keep at least half the window).
pub(super) const SIDEBAR_WIDTH: f32 = 272.;
const SIDEBAR_MIN: f32 = 180.;
const SIDEBAR_MAX: f32 = 600.;

/// The sidebar's width for a window `window_width` wide: `wanted`, within
/// the limits.
pub(super) fn sidebar_width(wanted: f32, window_width: f32) -> f32 {
    let max = SIDEBAR_MAX.min(window_width / 2.).max(SIDEBAR_MIN);
    if wanted.is_finite() { wanted.clamp(SIDEBAR_MIN, max) } else { SIDEBAR_WIDTH }
}

/// Dragging the sidebar's edge.
#[derive(Clone)]
pub(super) struct SidebarResize;

impl Render for SidebarResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl MainWindow {
    pub(super) fn rows(&self) -> Vec<Row> {
        /// A muted line in an open folder: still being read, or nothing in it.
        fn note_row(depth: usize, path: &Path, note: &'static str) -> Row {
            Row {
                depth,
                name: String::new(),
                path: path.to_path_buf(),
                kind: NodeKind::File,
                is_root: false,
                expanded: false,
                count: None,
                note: Some(note),
            }
        }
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
                    if !child.loaded {
                        out.push(note_row(depth + 1, &child.path, "Reading…"));
                    } else if child.children.is_empty() {
                        out.push(note_row(depth + 1, &child.path, "No text files"));
                    } else {
                        walk(child, depth + 1, expanded, out);
                    }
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
                count: folder.tree.as_ref().and_then(Node::file_count),
                note: None,
            });
            // Whether the folder is missing comes from the background scan,
            // never from a disk check while drawing (a dropped network drive
            // would freeze the window).
            let note = if folder.missing {
                Some("Folder not found. It may have been moved, renamed or deleted, or its drive isn't connected.")
            } else if !is_open {
                None
            } else {
                match &folder.tree {
                    None => Some("Scanning…"),
                    Some(tree) if tree.children.is_empty() => Some("No text files"),
                    Some(tree) => {
                        walk(tree, 1, &self.expanded, &mut rows);
                        None
                    }
                }
            };
            if let Some(note) = note {
                rows.push(note_row(1, &folder.path, note));
            }
        }
        rows
    }

    pub(super) fn click_row(&mut self, path: PathBuf, kind: NodeKind, window: &mut Window, cx: &mut Context<Self>) {
        match kind {
            NodeKind::Folder => {
                if !self.expanded.remove(&path) {
                    // Opening a folder reads it, if it hasn't been read.
                    let unread = self
                        .folders
                        .iter()
                        .position(|f| f.tree.as_ref().and_then(|t| t.find(&path)).is_some_and(|n| !n.loaded));
                    self.expanded.insert(path);
                    if let Some(ix) = unread {
                        self.rescan(ix, cx);
                    }
                }
                // Remembered for next time.
                self.save_settings(cx);
                cx.notify();
            }
            NodeKind::File => self.open_path(path, window, cx),
        }
    }

    // ---- File operations ---------------------------------------------------

    /// Rescan whichever sidebar folders contain `path`.
    fn rescan_containing(&mut self, path: &Path, cx: &mut Context<Self>) {
        for ix in 0..self.folders.len() {
            if path.starts_with(&self.folders[ix].path) {
                self.rescan(ix, cx);
            }
        }
    }

    /// A document in or at `path` is saving: moving it now would leave the
    /// save's copy at the old name, so it waits.
    fn refuse_while_saving(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let saving = self.all_docs().any(|d| {
            let d = d.read(cx);
            d.saving && d.file.as_ref().is_some_and(|f| f.starts_with(path))
        });
        if saving {
            self.report(format!("\u{201c}{}\u{201d} is still saving: try again in a moment", Self::name_safe(path)), cx);
        }
        saving
    }

    fn report(&mut self, message: String, cx: &mut Context<Self>) {
        self.status = Some(Status::error(message));
        cx.notify();
    }

    /// The sidebar folder a path is in, for Copy Relative Path.
    fn root_of(&self, path: &Path) -> Option<&Path> {
        self.folders
            .iter()
            .map(|f| f.path.as_path())
            .filter(|r| path.starts_with(r))
            .max_by_key(|r| r.as_os_str().len())
    }

    /// Open every sidebar folder `path` is in.
    fn expand_to(&mut self, path: &Path) {
        let mut dir = path.parent().map(Path::to_path_buf);
        while let Some(d) = dir.filter(|d| self.root_of(d).is_some()) {
            dir = d.parent().map(Path::to_path_buf);
            self.expanded.insert(d);
        }
    }

    /// Whether `path` is inside one of the sidebar's folders.
    pub(super) fn in_sidebar_folder(&self, path: &Path) -> bool {
        self.root_of(path).is_some()
    }

    /// Show in Sidebar: show the folder tree, open the folders `path` is in
    /// and scroll to its row.
    pub(super) fn show_in_sidebar(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.in_sidebar_folder(&path) {
            return;
        }
        self.expand_to(&path);
        self.show_folder_tree(cx);
        self.settings.sidebar_visible = true;
        self.save_settings(cx);
        self.refresh_menus(cx);
        // Scrolled to once the folders just opened have been read.
        self.show_in_tree = Some(path.clone());
        self.rescan_containing(&path, cx);
        cx.notify();
    }

    /// The sidebar folder `root` has been read: scroll to Show in Sidebar's
    /// file if it's in there, or say why it has no row.
    pub(super) fn scroll_to_shown_file(&mut self, root: &Path) {
        let Some(path) = self.show_in_tree.take_if(|p| p.starts_with(root)) else { return };
        if let Some(ix) = self.rows().iter().position(|r| r.note.is_none() && r.path == path) {
            self.tree_scroll.scroll_to_item(ix);
            return;
        }
        let hidden = !self.settings.show_hidden_files
            && path
                .strip_prefix(root)
                .is_ok_and(|p| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')));
        let why = if hidden { ": hidden files aren\u{2019}t shown (View \u{203a} Show Hidden Files)" } else { "" };
        self.status =
            Some(Status::info(format!("\u{201c}{}\u{201d} isn\u{2019}t listed in the sidebar{why}", Self::name_safe(&path))));
    }

    /// Folders were removed from the sidebar: Show in Sidebar's file goes
    /// too if none left holds it, so adding its folder again later doesn't
    /// scroll there.
    pub(super) fn forget_unlisted_file(&mut self) {
        if self.show_in_tree.as_ref().is_some_and(|p| !self.in_sidebar_folder(p)) {
            self.show_in_tree = None;
        }
    }

    /// What Copy Path and Copy Relative Path copy for `path`, `None` where
    /// they don't apply: the relative one outside the sidebar's folders,
    /// and both for a name with control characters (a newline, say), which
    /// could run a command when pasted into some shells (review finding).
    pub(super) fn paths_to_copy(&self, path: &Path) -> (Option<String>, Option<String>) {
        if path.to_string_lossy().chars().any(char::is_control) {
            return (None, None);
        }
        let relative = self
            .root_of(path)
            .and_then(|r| path.strip_prefix(r).ok())
            .filter(|r| !r.as_os_str().is_empty())
            .map(|r| r.display().to_string());
        (Some(path.display().to_string()), relative)
    }

    fn new_file(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // No extension: it's whatever it's named (the whole name is
        // selected, so typing main.c gives main.c).
        let path = unique_path(&dir, "Untitled", None);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                self.expanded.insert(dir);
                self.rescan_containing(&path, cx);
                self.open_path(path.clone(), window, cx);
                self.start_rename(path, window, cx);
            }
            Err(err) => self.report(format!("Couldn't create a file in {}: {err}", dir.display()), cx),
        }
    }

    fn new_folder(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let path = unique_path(&dir, "untitled folder", None);
        match std::fs::create_dir(&path) {
            Ok(()) => {
                self.expanded.insert(dir);
                self.rescan_containing(&path, cx);
                self.start_rename(path, window, cx);
            }
            Err(err) => self.report(format!("Couldn't create a folder in {}: {err}", dir.display()), cx),
        }
    }

    /// Duplicate a file as `name copy.ext` (then `name copy 2.ext`…), as Finder does.
    pub(super) fn duplicate(&mut self, path: PathBuf, cx: &mut Context<Self>) -> Option<PathBuf> {
        let dir = path.parent()?.to_path_buf();
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
        // If a file appears at the chosen name in the meantime (a sync
        // client, say), pick the next name rather than replace it.
        let mut last_err = None;
        for _ in 0..8 {
            let copy = unique_path(&dir, &format!("{stem} copy"), ext.as_deref());
            match crate::fsutil::copy_no_replace(&path, &copy) {
                Ok(()) => {
                    self.rescan_containing(&copy, cx);
                    return Some(copy);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last_err = Some(e),
                Err(e) => {
                    last_err = Some(e);
                    break;
                }
            }
        }
        let err = last_err.map(|e| e.to_string()).unwrap_or_default();
        self.report(format!("Couldn't duplicate {}: {err}", path.display()), cx);
        None
    }

    /// Start renaming a row in place: an editable field with the name, the
    /// part before the extension selected, as in Finder.
    pub(super) fn start_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let stem_len = match path.extension() {
            Some(ext) if path.is_file() => name.len() - ext.len() - 1,
            _ => name.len(),
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
        input.update(cx, |state, cx| {
            state.focus(window, cx);
            state.set_selected_range(0..stem_len, cx);
        });
        let target = path.clone();
        let sub = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let new_name = input.read(cx).value().to_string();
                this.finish_rename(target.clone(), new_name, window, cx);
            }
            InputEvent::Blur => {
                this.rename = None;
                cx.notify();
            }
            _ => {}
        });
        self.rename = Some(Rename { path, input, _subscription: sub });
        cx.notify();
    }

    fn finish_rename(&mut self, from: PathBuf, new_name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.rename = None;
        let old_name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if new_name == old_name {
            cx.notify();
            return;
        }
        if let Err(why) = valid_name(&new_name) {
            self.report(format!("Can't rename to \u{201c}{new_name}\u{201d}: {why}"), cx);
            return;
        }
        if self.refuse_while_saving(&from, cx) {
            return;
        }
        let Some(dir) = from.parent() else { return };
        let to = dir.join(&new_name);
        // Never replaces an existing file, with no gap between check and rename.
        match crate::fsutil::rename_no_replace(&from, &to) {
            Ok(()) => {
                self.path_moved(&from, &to, window, cx);
                self.rescan_containing(&to, cx);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                self.report(format!("\u{201c}{new_name}\u{201d} already exists"), cx)
            }
            Err(err) => self.report(format!("Couldn't rename {}: {err}", from.display()), cx),
        }
    }

    /// Keep every open document, and expanded folders, pointing at a file or
    /// folder that was renamed or moved.
    pub(super) fn path_moved(&mut self, from: &Path, to: &Path, _window: &mut Window, cx: &mut Context<Self>) {
        // Each document showing it (or something inside it) follows.
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            doc.update(cx, |d, cx| d.path_moved(from, to, cx));
        }
        let expanded: Vec<PathBuf> = self.expanded.iter().filter(|p| p.starts_with(from)).cloned().collect();
        for p in expanded {
            self.expanded.remove(&p);
            if let Ok(rest) = p.strip_prefix(from) {
                self.expanded.insert(to.join(rest));
            }
        }
        cx.notify();
    }

    /// Move a file or folder to the Trash; ⌘Z puts it back. A folder is
    /// asked about first, saying how much is in it: the sidebar lists only
    /// text files, so it can look emptier than it is. Documents open from
    /// it are cleared first, each asking about unsaved changes.
    pub(super) fn trash(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_while_saving(&path, cx) {
            return;
        }
        if !crate::trashing::can_trash(&path) {
            self.report(
                format!("macOS doesn\u{2019}t allow moving \u{201c}{}\u{201d} to the Trash", Self::name_safe(&path)),
                cx,
            );
            return;
        }
        let is_folder = path.symlink_metadata().is_ok_and(|m| m.is_dir());
        if !is_folder {
            self.trash_now(path, window, cx);
            return;
        }
        // Counted away from the window: a big folder takes a while.
        let count = cx.background_executor().spawn({
            let path = path.clone();
            async move { crate::trashing::count_contents(&path, TRASH_COUNT_LIMIT) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let contents = count.await;
            let _ = this.update_in(cx, |_, window, cx| {
                let name = Self::name_safe(&path);
                let detail = format!(
                    "{}\n\nYou can put it back with \u{2318}Z.",
                    crate::trashing::describe_contents(&contents)
                );
                let answer = window.prompt(
                    PromptLevel::Warning,
                    &format!("Move the folder \u{201c}{name}\u{201d} to the Trash?"),
                    Some(&detail),
                    &["Move to Trash", "Cancel"],
                    cx,
                );
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(0) = answer.await {
                        let _ = this.update_in(cx, |this, window, cx| this.trash_now(path, window, cx));
                    }
                })
                .detach();
            });
        })
        .detach();
    }

    fn trash_now(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let target = path.clone();
        let go = move |this: &mut Self, _window: &mut Window, cx: &mut Context<Self>| {
            match crate::trashing::move_to_trash(&path) {
                Ok(trashed) => {
                    this.rescan_containing(&path, cx);
                    this.status = Some(Status::info(format!(
                        "Moved \u{201c}{}\u{201d} to the Trash: \u{2318}Z puts it back",
                        Self::name_safe(&path)
                    )));
                    this.trashed.push((path, trashed));
                    cx.notify();
                }
                Err(err) => this.report(format!("Couldn't move {} to the Trash: {err}", path.display()), cx),
            }
        };
        self.clear_docs_inside(target, false, window, cx, Box::new(go));
    }

    /// ⌘Z after Move to Trash: the last item trashed goes back where it was
    /// (not over anything new there). True if there was one.
    pub(super) fn undo_trash(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((original, trashed)) = self.trashed.pop() else {
            return false;
        };
        let name = Self::name_safe(&original);
        match crate::trashing::put_back(&trashed, &original) {
            Ok(()) => {
                self.rescan_containing(&original, cx);
                self.status = Some(Status::info(format!("Put \u{201c}{name}\u{201d} back")));
                cx.notify();
            }
            Err(err) => self.report(format!("Couldn't put \u{201c}{name}\u{201d} back ({err}); it's in the Trash"), cx),
        }
        true
    }

    fn name_safe(path: &Path) -> String {
        crate::links::display_safe(&path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
    }

    // ---- File menu: the open document ---------------------------------------

    /// Help pages are part of the app: never renamed or moved (that would
    /// take them out of the app, and break its signature). True if the
    /// document in front is one, after saying so.
    fn refuse_help_change(&mut self, cx: &mut Context<Self>) -> bool {
        let doc = self.doc().clone();
        if !doc.read(cx).is_help() {
            return false;
        }
        doc.update(cx, |d, cx| {
            d.status = Some(Status::info("Help pages can\u{2019}t be changed"));
            cx.notify();
        });
        true
    }

    /// File > Duplicate: copy the open document and open the copy.
    pub(super) fn duplicate_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let doc = self.doc().clone();
        let Some(file) = doc.read(cx).file.clone() else { return };
        let main = cx.entity().downgrade();
        let handle = window.window_handle();
        doc.update(cx, |d, cx| {
            d.save_then(window, cx, move |_, _, cx| {
                // Back in the window once the save is done.
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        main.update(cx, |this, cx| {
                            if let Some(copy) = this.duplicate(file, cx) {
                                this.open_in_new_tab(copy, window, cx);
                            }
                        })
                    });
                });
            })
        });
    }

    /// File > Rename…: in place in the sidebar when the file is listed
    /// there, otherwise through a save panel.
    pub(super) fn rename_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_help_change(cx) {
            return;
        }
        let Some(file) = self.doc().read(cx).file.clone() else { return };
        if self.root_of(&file).is_some() {
            // Make sure its row is visible.
            self.expand_to(&file);
            // The folders just opened are read, so the row appears.
            self.rescan_containing(&file, cx);
            self.settings.sidebar_visible = true;
            self.start_rename(file, window, cx);
        } else {
            self.move_document(window, cx);
        }
    }

    /// File > Move To…: choose a new name and folder in a save panel.
    pub(super) fn move_document(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refuse_help_change(cx) {
            return;
        }
        let Some(file) = self.doc().read(cx).file.clone() else { return };
        let dir = file.parent().map(Path::to_path_buf).unwrap_or_default();
        let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
        let rx = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = rx.await else { return };
            this.update_in(cx, |this, window, cx| {
                if to == file || this.refuse_while_saving(&file, cx) {
                    return;
                }
                let is_link = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink());
                let done = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    this.path_moved(&file, &to, window, cx);
                    this.rescan_containing(&file, cx);
                    this.rescan_containing(&to, cx);
                };
                match std::fs::rename(&file, &to) {
                    Ok(()) => done(this, window, cx),
                    // Only a move to another drive falls back to copy and remove
                    // (and never for a symlink, whose target would be copied).
                    Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices && !is_link => {
                        match std::fs::copy(&file, &to) {
                            Ok(_) => match std::fs::remove_file(&file) {
                                Ok(()) => done(this, window, cx),
                                Err(e) => this.report(
                                    format!("Copied to {}, but couldn't remove the original: {e}", to.display()),
                                    cx,
                                ),
                            },
                            Err(e) => this.report(format!("Couldn't move {}: {e}", file.display()), cx),
                        }
                    }
                    Err(err) => this.report(format!("Couldn't move {}: {err}", file.display()), cx),
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- The right-click menu ------------------------------------------------

    fn context_menu(&self, target: Target, menu: PopupMenu) -> PopupMenu {
        let view = self.weak_self.clone();
        let item = |label: &str, f: Box<dyn Fn(&mut MainWindow, &mut Window, &mut Context<MainWindow>)>| {
            let view = view.clone();
            let f = std::rc::Rc::new(f);
            PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                let f = f.clone();
                view.update(cx, |this, cx| f(this, window, cx)).ok();
            })
        };
        let path = target.path.clone();
        let is_folder = target.kind == NodeKind::Folder;
        // New items go inside a folder, or next to a file.
        let dir = if is_folder { path.clone() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (full, relative) = self.paths_to_copy(&path);

        // A file: where to open it.
        let menu = if is_folder {
            menu
        } else {
            let (p1, p2) = (path.clone(), path.clone());
            menu.item(item(
                "Open in New Tab",
                Box::new(move |this, window, cx| this.open_in_new_tab(p1.clone(), window, cx)),
            ))
            .item(item("Open to the Side", {
                let p = path.clone();
                Box::new(move |this, window, cx| this.open_to_the_side(p.clone(), window, cx))
            }))
            .item(item("Open in New Window", Box::new(move |this, _, cx| this.open_in_new_window(p2.clone(), cx))))
            .separator()
        };
        let mut menu = menu
            .item(item("New File", {
                let dir = dir.clone();
                Box::new(move |this, window, cx| this.new_file(dir.clone(), window, cx))
            }))
            .item(item("New Folder", {
                let dir = dir.clone();
                Box::new(move |this, window, cx| this.new_folder(dir.clone(), window, cx))
            }));
        if let Some(full) = full {
            menu = menu.separator().item(item(
                "Copy Path",
                Box::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(full.clone()))),
            ));
        }
        if let Some(relative) = relative.filter(|_| !target.is_root) {
            menu = menu.item(item(
                "Copy Relative Path",
                Box::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(relative.clone()))),
            ));
        }
        menu = menu.separator();
        if !is_folder {
            menu = menu.item(item("Duplicate", {
                let p = path.clone();
                Box::new(move |this, _, cx| {
                    this.duplicate(p.clone(), cx);
                })
            }));
        }
        if !target.is_root {
            menu = menu.item(item("Rename…", {
                let p = path.clone();
                Box::new(move |this, window, cx| this.start_rename(p.clone(), window, cx))
            }));
        }
        menu = menu.separator();
        menu = if is_folder {
            let p = path.clone();
            menu.item(item("Open in Finder", Box::new(move |_, _, cx| open_folder_in_finder(&p, cx))))
        } else {
            let p = path.clone();
            // Reveals the file inside its folder.
            menu.item(item("Show in Finder", Box::new(move |_, _, cx| cx.reveal_path(&p))))
        };
        let _ = name;
        if target.is_root {
            let p = path.clone();
            menu.separator()
                .item(item("Remove from Sidebar", Box::new(move |this, window, cx| this.remove_folder(&p, window, cx))))
        } else if crate::trashing::can_trash(&path) {
            let p = path.clone();
            menu.separator().item(item("Move to Trash", Box::new(move |this, window, cx| this.trash(p.clone(), window, cx))))
        } else {
            // As in Finder: not offered for what macOS protects (a home
            // folder, Documents, /Applications, system apps).
            menu
        }
    }

    // ---- Drawing ---------------------------------------------------------------

    pub(super) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Built first: it needs `cx` mutably, the rest borrows the theme.
        let search_panel = self.files_search.active.then(|| self.render_files_search(cx));
        let sidebar_button = self.render_sidebar_button(cx);
        let theme = cx.theme();
        let (fg, muted, active_bg, hover_bg) =
            (theme.sidebar_foreground, theme.muted_foreground, theme.sidebar_accent, theme.secondary_hover);
        let current = self.doc().read(cx).file.clone();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let renaming = self.rename.as_ref().map(|r| (r.path.clone(), r.input.clone()));
        let searching = self.files_search.active;

        let rows = self.rows().into_iter().enumerate().map(|(ix, row)| {
            let indent = px(8. + row.depth as f32 * 14.);
            if let Some(note) = row.note {
                return div()
                    .pl(indent + px(22.))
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
            let icon: AnyElement = match (&row.kind, row.expanded) {
                (NodeKind::Folder, true) => {
                    Icon::new(IconName::FolderOpen).size_4().text_color(muted).into_any_element()
                }
                (NodeKind::Folder, false) => {
                    Icon::new(IconName::FolderClosed).size_4().text_color(muted).into_any_element()
                }
                (NodeKind::File, _) => Icon::new(IconName::FileText).size_4().text_color(muted).into_any_element(),
            };
            let subtitle = row.is_root.then(|| {
                let shown = match &home {
                    Some(h) if row.path.starts_with(h) => format!("~/{}", row.path.strip_prefix(h).unwrap().display()),
                    _ => row.path.display().to_string(),
                };
                links::display_safe(&shown)
            });
            let label: AnyElement = match &renaming {
                Some((p, input)) if *p == row.path => Input::new(input).small().into_any_element(),
                _ => div()
                    .text_sm()
                    .truncate()
                    .when(row.is_root, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(links::display_safe(&row.name))
                    .into_any_element(),
            };
            let target = Target { path: row.path.clone(), kind: row.kind.clone(), is_root: row.is_root };
            let view = cx.entity().downgrade();
            let remove_path = row.path.clone();
            h_flex()
                .id(("row", ix))
                .w_full()
                .gap_1p5()
                .pl(indent)
                .pr_2()
                .py(px(3.))
                .rounded_md()
                .when(row.is_root, |d| d.mt_2())
                .when(is_current, |d| d.bg(active_bg))
                .when(!is_current, |d| d.hover(|s| s.bg(hover_bg)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    // ⌘-click opens a file in a new tab, ⌥-click beside the
                    // document in front.
                    if kind == NodeKind::File && event.modifiers().platform {
                        this.open_in_new_tab(path.clone(), window, cx);
                    } else if kind == NodeKind::File && event.modifiers().alt {
                        this.open_to_the_side(path.clone(), window, cx);
                    } else {
                        this.click_row(path.clone(), kind.clone(), window, cx);
                    }
                }))
                .context_menu(move |menu, _, cx| match view.upgrade() {
                    Some(view) => view.read(cx).context_menu(target.clone(), menu),
                    None => menu,
                })
                .child(icon)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(label)
                        .children(subtitle.map(|s| div().text_xs().text_color(muted).truncate().child(s))),
                )
                // No number for 0: it read as "this folder is empty" for a folder
                // that holds only folders.
                .when_some(
                    row.count.filter(|&n| n > 0 && row.kind == NodeKind::Folder && (!row.expanded || row.is_root)),
                    |d, n| d.child(div().text_xs().text_color(muted).child(n.to_string())),
                )
                .when(row.is_root, |d| {
                    d.child(
                        Button::new(("remove", ix))
                            .icon(IconName::X)
                            .xsmall()
                            .ghost()
                            .tooltip("Remove from sidebar (files are not touched)")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.remove_folder(&remove_path, window, cx);
                            })),
                    )
                })
                .into_any_element()
        });

        let width = sidebar_width(self.settings.sidebar_width, f32::from(window.bounds().size.width));
        v_flex()
            .relative()
            .h_full()
            .w(px(width))
            .flex_none()
            // Its right edge: drag to resize, double-click for the usual width.
            // Drawn last (deferred), over the rows and the editor's edge.
            .child(deferred(
                div()
                    .id("sidebar-edge")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(-3.))
                    .w(px(6.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_drag(SidebarResize, |r, _, _, cx| cx.new(|_| r.clone()))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            if e.click_count == 2 {
                                this.settings.sidebar_width = SIDEBAR_WIDTH;
                                this.save_settings(cx);
                                cx.notify();
                            }
                        }),
                    ),
            ))
            .bg(theme.sidebar)
            .text_color(fg)
            .border_r_1()
            .border_color(theme.sidebar_border)
            // The top bar runs across the sidebar too, as tall as the tab bar
            // beside it, with the button that hides the sidebar.
            .child(
                h_flex()
                    .flex_none()
                    .h(px(31.))
                    .px_2()
                    .bg(theme.title_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .child(sidebar_button),
            )
            .child(
                h_flex()
                    .px_3()
                    .pt_3()
                    .pb_1()
                    .gap_1()
                    // Files or Search (Find in Files).
                    .child(
                        Button::new("sidebar-files")
                            .icon(IconName::Files)
                            .xsmall()
                            .ghost()
                            .selected(!searching)
                            .tooltip("Folders")
                            .on_click(cx.listener(|this, _, _, cx| this.show_folder_tree(cx))),
                    )
                    .child(
                        Button::new("sidebar-search")
                            .icon(IconName::Search)
                            .xsmall()
                            .ghost()
                            .selected(searching)
                            .tooltip("Find in Files (⇧⌘F)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.find_in_files(&super::files_panel::FindInFiles, window, cx)
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .pl_1()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child(if searching { "SEARCH" } else { "FOLDERS" }),
                    ),
            )
            .children(search_panel)
            .when(!searching, |d| d.child(
                div()
                    .id("tree")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.tree_scroll)
                    .px_2()
                    .pb_2()
                    .children(rows)
                    .when(self.folders.is_empty(), |d| {
                        d.child(
                            div().p_3().text_sm().text_color(muted).child(
                                "Open any folder on your Mac. mscribe shows the text files inside it and never moves or copies them.",
                            ),
                        )
                    }),
            ))
            .when(!searching, |d| d.child(
                div().p_3().border_t_1().border_color(theme.sidebar_border).child(
                    Button::new("add-folder")
                        .label("Open Folder…")
                        .small()
                        .outline()
                        .w_full()
                        .on_click(cx.listener(|this, _, window, cx| this.add_folder(&AddFolder, window, cx))),
                ),
            ))
    }
}

/// Open a folder in a Finder window, through macOS. A package (an app,
/// say) is only ever revealed, never opened: opening it would launch it
/// (security review).
fn open_folder_in_finder(path: &Path, cx: &mut App) {
    if crate::library::is_package(path) || !path.is_dir() {
        cx.reveal_path(path);
        return;
    }
    // A real folder (not a package, checked above) opens in Finder.
    super::open_with_macos(path, cx);
}

/// A path in `dir` named `stem` (plus `.ext`) that doesn't exist yet:
/// `stem`, then `stem 2`, `stem 3`…
fn unique_path(dir: &Path, stem: &str, ext: Option<&str>) -> PathBuf {
    let name = |n: usize| {
        let base = if n == 1 { stem.to_string() } else { format!("{stem} {n}") };
        match ext {
            Some(e) => format!("{base}.{e}"),
            None => base,
        }
    };
    (1..).map(|n| dir.join(name(n))).find(|p| !p.exists()).unwrap()
}

/// Whether a new file or folder name is acceptable.
fn valid_name(name: &str) -> Result<(), &'static str> {
    if name.trim().is_empty() {
        Err("the name is empty")
    } else if name == "." || name == ".." {
        Err("that name is reserved")
    } else if name.contains('/') || name.contains(':') {
        Err("names can't contain \u{201c}/\u{201d} or \u{201c}:\u{201d}")
    } else if name.chars().any(char::is_control) {
        Err("names can't contain control characters")
    } else if name.len() > 255 {
        Err("the name is too long")
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that would bring in gpui_kit's `test` macro (with
    // test-support on) and shadow Rust's own `#[test]`.
    use super::{unique_path, valid_name};

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join(format!("mscribe-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "Untitled", Some("md")), dir.join("Untitled.md"));
        std::fs::write(dir.join("Untitled.md"), "").unwrap();
        assert_eq!(unique_path(&dir, "Untitled", Some("md")), dir.join("Untitled 2.md"));
        std::fs::write(dir.join("notes copy.md"), "").unwrap();
        assert_eq!(unique_path(&dir, "notes copy", Some("md")), dir.join("notes copy 2.md"));
        assert_eq!(unique_path(&dir, "untitled folder", None), dir.join("untitled folder"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn name_rules() {
        assert!(valid_name("notes.md").is_ok());
        assert!(valid_name("Q4 plan (draft).md").is_ok());
        assert!(valid_name("").is_err());
        assert!(valid_name("a/b").is_err());
        assert!(valid_name("a:b").is_err());
        assert!(valid_name("..").is_err());
        assert!(valid_name("line\nbreak").is_err());
    }
}

#[cfg(test)]
mod width_tests {
    // Not `super::*`: that brings GPUI's `test` attribute, not Rust's.
    use super::{SIDEBAR_MAX, SIDEBAR_MIN, SIDEBAR_WIDTH, sidebar_width};

    #[test]
    fn sidebar_width_limits() {
        assert_eq!(sidebar_width(300., 1400.), 300.);
        assert_eq!(sidebar_width(50., 1400.), SIDEBAR_MIN, "not narrower than its least");
        assert_eq!(sidebar_width(900., 1400.), SIDEBAR_MAX, "not wider than its most");
        assert_eq!(sidebar_width(500., 800.), 400., "the documents keep half the window");
        assert_eq!(sidebar_width(500., 300.), SIDEBAR_MIN, "a tiny window: its least");
        assert_eq!(sidebar_width(f32::NAN, 1400.), SIDEBAR_WIDTH);
    }
}
