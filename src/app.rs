//! The main mscribe window: folder sidebar, editor, live preview.

mod doc;
mod files_panel;
mod find;
mod history;
mod menus;
mod reader;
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
pub use windows::{front as front_window, open_window, reset_all, restore_session, save_session};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::fonts;
use crate::library::{self, Node};
use crate::links;
use crate::settings::{Layout, ReadingWidth, Settings, ThemeChoice};
use crate::terminal_theme::MarkdownPalette;
use crate::theme_store::ThemeStore;
use crate::watcher::{Change, Watcher};

actions!(
    mscribe,
    [
        AddFolder,
        OpenFile,
        Save,
        ImportTheme,
        ToggleSidebar,
        ToggleHiddenFiles,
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
    /// Set to stop the scan running for this folder: a newer one started, or
    /// the folder was removed from the sidebar.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Folder {
    fn new(path: PathBuf) -> Self {
        Self { path, tree: None, missing: false, cancel: Default::default() }
    }

    /// Stop its scan, if one is running.
    fn stop_scan(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Something another app did to the open file.
enum DiskNotice {
    /// Changed on disk while there were unsaved edits; holds the disk text.
    Changed(String),
    Deleted,
    /// Still there but can't be read as text (another encoding, too large,
    /// a read error): it can't be compared, so saving waits for a decision.
    Unreadable(String, Option<crate::disk::Stamp>),
}

pub struct MainWindow {
    settings: Settings,
    folders: Vec<Folder>,
    expanded: HashSet<PathBuf>,
    watcher: Option<Watcher>,
    themes: ThemeStore,
    palette: Option<MarkdownPalette>,
    /// A short message for the status bar about the window (folders,
    /// themes); documents have their own.
    status: Option<Status>,
    focus_handle: FocusHandle,
    /// Find in Files, the sidebar's Search mode.
    files_search: files_panel::FilesSearch,
    /// The sidebar's folder tree, how far it's scrolled.
    tree_scroll: ScrollHandle,
    /// Show in Sidebar's file, until the folders it's in have been read.
    show_in_tree: Option<PathBuf>,
    /// A sidebar row being renamed in place.
    rename: Option<sidebar::Rename>,
    /// This window's own handle, for menus built outside a render.
    weak_self: WeakEntity<Self>,
    /// Installed font families, read once at startup.
    installed_fonts: std::collections::BTreeSet<String>,
    /// The resolved fonts in use (a removed font falls back to the default).
    reading_family: SharedString,
    mono_family: SharedString,
    /// Kept alive: window activation and light/dark changes.
    _subscriptions: Vec<Subscription>,
    /// Each document's event subscription, dropped when its tab closes.
    doc_subscriptions: std::collections::HashMap<EntityId, Subscription>,
    /// The documents: one or more groups side by side, each with tabs.
    groups: Vec<tabs::Group>,
    /// The group with the focus; its active tab is the document in front.
    focused_group: usize,
    /// What Move to Trash moved, (from, to), most recent last: ⌘Z puts it
    /// back, until another key is pressed.
    trashed: Vec<(PathBuf, PathBuf)>,
}

impl MainWindow {
    /// `open` is a file given on the command line (`mscribe notes.md`),
    /// opened in place of the last file from the previous session.
    /// `restore_last` reopens the last file when `open` is `None` (at
    /// launch; not for File › New Window).
    pub fn new(open: Option<PathBuf>, restore_last: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Tests each start from the defaults: the settings file they share
        // is saved by tests running at the same time.
        let mut settings = if cfg!(test) { Settings::default() } else { Settings::load() };
        // Saved on, but Neovim has gone since: start with it off.
        if settings.vim_enabled && crate::nvim::rpc::locate().is_none() {
            settings.vim_enabled = false;
        }
        let mut subs = Vec::new();
        subs.push(cx.observe_window_activation(window, |this, window, cx| this.became_active(window, cx)));
        subs.push(cx.observe_window_appearance(window, |this, window, cx| {
            if this.settings.theme == ThemeChoice::System {
                this.apply_theme(window, cx);
            }
        }));

        // The folders open last time, else every sidebar folder.
        let expanded = match &settings.open_folders {
            Some(open) => kept_open_folders(open, &settings.folders).into_iter().collect(),
            None => settings.folders.iter().cloned().collect(),
        };
        let folders = settings.folders.iter().map(|p| Folder::new(p.clone())).collect();
        let mut this = Self {
            settings,
            folders,
            expanded,
            watcher: None,
            themes: ThemeStore::load(),
            palette: None,
            status: None,
            focus_handle: cx.focus_handle(),
            files_search: files_panel::FilesSearch::default(),
            rename: None,
            weak_self: cx.entity().downgrade(),
            installed_fonts: fonts::installed_families(cx),
            reading_family: fonts::SYSTEM_FONT.into(),
            mono_family: fonts::DEFAULT_MONO.into(),
            _subscriptions: subs,
            doc_subscriptions: Default::default(),
            groups: Vec::new(),
            focused_group: 0,
            trashed: Vec::new(),
            tree_scroll: ScrollHandle::new(),
            show_in_tree: None,
        };
        this.apply_theme(window, cx);
        let first = this.new_doc(window, cx);
        this.groups.push(tabs::Group { tabs: vec![first], active: 0 });
        this.refresh_menus(cx);
        this.start_watching(window, cx);
        for ix in 0..this.folders.len() {
            this.rescan(ix, cx);
        }
        let last = if restore_last { this.settings.last_file.clone() } else { None };
        if let Some(path) = open.or(last).filter(|p| p.exists()) {
            this.open_path(path, window, cx);
        }
        this.install_close_guard(window, cx);
        this.focus_handle.focus(window, cx);
        this
    }

    /// What every document gets from the window.
    fn shared(&self) -> doc::Shared {
        doc::Shared {
            settings: self.settings.clone(),
            folder_paths: self.folders.iter().map(|f| f.path.clone()).collect(),
            reading_family: self.reading_family.clone(),
            mono_family: self.mono_family.clone(),
        }
    }

    /// Pass the window's settings, folders and fonts on to every document.
    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shared = self.shared();
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            let shared = shared.clone();
            doc.update(cx, |d, cx| d.set_shared(shared, window, cx));
        }
        cx.notify();
    }

    // ---- Folders ---------------------------------------------------------

    fn add_folder(&mut self, _: &AddFolder, _: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Open Folder".into()),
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
            // Already in the sidebar: choosing it again grants access again
            // (a folder whose access was lost, in the App Sandbox).
            if let Some(ix) = self.folders.iter().position(|f| f.path == path) {
                crate::access::remember(&path, cx);
                self.rescan(ix, cx);
                continue;
            }
            // An app or installer is a folder too, but never a sidebar folder.
            if library::is_package(&path) {
                self.status =
                    Some(Status::error(format!("{} is an app or package, not a folder of notes", path.display())));
                continue;
            }
            self.expanded.insert(path.clone());
            // Keep access to it after relaunching (App Sandbox).
            crate::access::remember(&path, cx);
            self.settings.folders.push(path.clone());
            self.folders.push(Folder::new(path));
            self.rescan(self.folders.len() - 1, cx);
        }
        self.save_settings(cx);
        self.share_folders(cx);
        self.refresh_watches(cx);
        cx.notify();
    }

    /// Tell every document the sidebar folders (images may come from them).
    fn share_folders(&mut self, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self.folders.iter().map(|f| f.path.clone()).collect();
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            let paths = paths.clone();
            doc.update(cx, |d, cx| {
                d.folder_paths = paths;
                cx.notify();
            });
        }
    }

    /// Clear every document whose file is inside `path` (and, with
    /// `unless_elsewhere`, not in another sidebar folder), asking about
    /// unsaved changes one at a time; then `then`. Cancel stops.
    fn clear_docs_inside(
        &mut self,
        path: PathBuf,
        unless_elsewhere: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: tabs::WindowThen,
    ) {
        let inside = |file: &Path| {
            file.starts_with(&path)
                && !(unless_elsewhere && self.folders.iter().any(|o| o.path != path && file.starts_with(&o.path)))
        };
        let next = self.all_docs().find(|d| d.read(cx).file.as_deref().is_some_and(inside)).cloned();
        let Some(doc) = next else {
            then(self, window, cx);
            return;
        };
        if let Some((g, t)) = self.position_of(doc.entity_id()) {
            self.activate(g, t, window, cx);
        }
        let main = cx.entity().downgrade();
        let handle = window.window_handle();
        doc.update(cx, |d, cx| {
            d.confirm_discard(window, cx, move |d, window, cx| {
                d.clear_document(window, cx);
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        main.update(cx, |this, cx| this.clear_docs_inside(path, unless_elsewhere, window, cx, then))
                    });
                });
            })
        });
    }

    /// Remove a folder from the sidebar (its files aren't touched). A
    /// document open from it closes too, after asking about unsaved changes,
    /// unless another sidebar folder still contains it.
    fn remove_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.to_path_buf();
        let keep = path.clone();
        self.clear_docs_inside(
            path,
            true,
            window,
            cx,
            Box::new(move |this, _, cx| {
                // Its scan, and a Find in Files walk through it, stop.
                for folder in this.folders.iter().filter(|f| f.path == keep) {
                    folder.stop_scan();
                }
                this.stop_files_search();
                this.folders.retain(|f| f.path != keep);
                this.forget_unlisted_file();
                this.settings.folders.retain(|p| *p != keep);
                // mscribe loses access to it too (security review #17).
                crate::access::forget(&keep, cx);
                this.save_settings(cx);
                this.share_folders(cx);
                this.refresh_watches(cx);
                cx.notify();
            }),
        );
    }

    /// Read a folder on a background thread: its top level and the
    /// sub-folders open in the sidebar (see `library::scan`). A scan already
    /// running for it stops.
    fn rescan(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.folders[ix].stop_scan();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.folders[ix].cancel = cancel.clone();
        let path = self.folders[ix].path.clone();
        let scan_path = path.clone();
        let show_hidden = self.settings.show_hidden_files;
        let open = self.expanded.clone();
        let task = cx.background_executor().spawn(async move {
            let tree = library::scan(&scan_path, show_hidden, &open, &cancel);
            (tree, !scan_path.is_dir(), cancel)
        });
        cx.spawn(async move |this, cx| {
            let (tree, missing, cancel) = task.await;
            // A stopped scan's result is incomplete: a newer one replaces it,
            // or the folder is gone.
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            this.update(cx, |this, cx| {
                if let Some(folder) = this.folders.iter_mut().find(|f| f.path == path) {
                    folder.tree = Some(tree);
                    folder.missing = missing;
                    this.scroll_to_shown_file(&path);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ---- Files -----------------------------------------------------------

    /// File › Open… (⌘O): files and folders. Folders join the sidebar;
    /// the first file opens here, any others in tabs of their own.
    fn open_file(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            this.update_in(cx, |this, window, cx| this.open_chosen(paths, window, cx)).ok();
        })
        .detach();
    }

    /// Open what was chosen in the Open panel.
    pub(super) fn open_chosen(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
        if !folders.is_empty() {
            self.add_folder_paths(folders, cx);
        }
        for (ix, file) in files.into_iter().enumerate() {
            if ix == 0 {
                self.open_path(file, window, cx);
            } else {
                self.open_in_new_tab(file, window, cx);
            }
        }
    }

    // ---- Changes on disk -------------------------------------------------

    fn start_watching(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Not in tests: the watcher's thread would wake the window's task
        // from outside the test scheduler's thread when a window closes.
        if cfg!(test) {
            return;
        }
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        match Watcher::new(tx) {
            Ok(w) => self.watcher = Some(w),
            Err(err) => {
                eprintln!("mscribe: not watching for changes on disk: {err}");
                return;
            }
        }
        self.refresh_watches(cx);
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

    /// Watch every sidebar folder, and the folder of each open document that
    /// isn't inside one of them.
    pub(super) fn refresh_watches(&mut self, cx: &App) {
        // Documents still opening may be on an unreachable server: don't
        // touch their folders from the main thread.
        let files: Vec<PathBuf> = self
            .all_docs()
            .filter_map(|d| {
                let d = d.read(cx);
                if d.loading { None } else { d.file.clone() }
            })
            .collect();
        let Some(watcher) = self.watcher.as_mut() else { return };
        let mut wanted: std::collections::HashMap<PathBuf, bool> =
            self.folders.iter().filter(|f| f.path.is_dir()).map(|f| (f.path.clone(), true)).collect();
        for file in files {
            if !self.folders.iter().any(|f| file.starts_with(&f.path))
                && let Some(dir) = file.parent()
                && dir.is_dir()
            {
                wanted.insert(dir.to_path_buf(), false);
            }
        }
        watcher.set(wanted);
    }

    fn on_disk_change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        // Sidebar: rescan folders where Markdown files or folders changed.
        let (show_hidden, expanded) = (self.settings.show_hidden_files, &self.expanded);
        let relevant = |p: &PathBuf, root: &Path| sidebar_shows_change(p, root, show_hidden, expanded);
        let rescan: Vec<usize> = (self.folders.iter().enumerate())
            .filter(|(_, f)| match &change {
                Change::Everything => true,
                Change::Paths(paths) => paths.iter().any(|p| p.starts_with(&f.path) && relevant(p, &f.path)),
            })
            .map(|(ix, _)| ix)
            .collect();
        for ix in rescan {
            self.rescan(ix, cx);
        }

        // Every open document checks its own file.
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            doc.update(cx, |d, cx| d.on_disk_change(&change, window, cx));
        }
    }

    /// Ask before the window closes with unsaved changes.
    fn install_close_guard(&self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let Some(view) = view.upgrade() else { return true };
            if !view.read(cx).any_dirty(cx) {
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

    /// Rebuild the menu bar so its checkmarks match the settings and the
    /// document in front.
    pub(super) fn refresh_menus(&self, cx: &mut Context<Self>) {
        let mut shown = self.settings.clone();
        if let Some(doc) = self.groups.get(self.focused_group).and_then(|g| g.tabs.get(g.active)) {
            let d = doc.read(cx);
            shown.layout = d.settings.layout;
            shown.width = d.settings.width;
        }
        cx.set_menus(menus::build_menus(&shown));
    }

    /// Turn Vim on or off, in every document.
    /// It stays off without a Neovim to run (Settings says why).
    pub(crate) fn set_vim_enabled(&mut self, enabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        if enabled && crate::nvim::rpc::locate().is_none() {
            return;
        }
        self.settings.vim_enabled = enabled;
        self.save_settings(cx);
        self.share(window, cx);
        self.refresh_menus(cx);
    }

    /// Turn remembering `:` and `/` history on or off. Off forgets it at
    /// once: in every document's memory and on disk.
    pub(crate) fn set_remember_vim_history(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.remember_vim_history = on;
        self.save_settings(cx);
        self.share(window, cx);
        if !on {
            for doc in self.all_docs().cloned().collect::<Vec<_>>() {
                doc.update(cx, |d, cx| d.forget_vim_history(cx));
            }
            vim_adapter::forget_saved_history();
        }
        self.refresh_menus(cx);
    }

    /// View › Sync Scrolling.
    pub(super) fn set_sync_scrolling(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.sync_scrolling = on;
        self.save_settings(cx);
        self.share(window, cx);
        self.refresh_menus(cx);
    }

    /// Format > Font > Bigger / Smaller / Actual Size: the document text
    /// size, remembered between launches.
    fn set_text_size(&mut self, size: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.text_size = size;
        self.save_settings(cx);
        self.share(window, cx);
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
        let config = |dark: bool| {
            serde_json::from_value::<ThemeConfig>(MarkdownPalette::builtin(dark).to_theme_json())
                .map(Rc::new)
                .unwrap_or_else(|_| {
                    // Can't happen (tested); GPUI Kit's own themes, then.
                    let registry = ThemeRegistry::global(cx);
                    if dark { registry.default_dark_theme() } else { registry.default_light_theme() }.clone()
                })
        };
        let (light, dark_cfg) = (config(false), config(true));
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
        if self.settings.raise_contrast != old_contrast {
            self.apply_theme(window, cx);
        }
        self.apply_text_settings(cx);
        self.share(window, cx);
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
        // Every document draws with them.
        let (reading, mono) = (self.reading_family.clone(), self.mono_family.clone());
        for doc in self.all_docs().cloned().collect::<Vec<_>>() {
            let (reading, mono) = (reading.clone(), mono.clone());
            doc.update(cx, |d, cx| {
                d.reading_family = reading;
                d.mono_family = mono;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// Save the settings and pass them to the other windows. The sidebar's
    /// open folders go with them, to open again next time.
    fn save_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.open_folders = Some(self.open_folders());
        if let Err(err) = self.settings.save() {
            self.status = Some(Status::error(format!("Couldn't save settings: {err:#}")));
        }
        self.broadcast_settings(cx);
    }

    /// The open folders inside sidebar folders, to save (see
    /// `kept_open_folders`).
    fn open_folders(&self) -> Vec<PathBuf> {
        let roots: Vec<PathBuf> = self.folders.iter().map(|f| f.path.clone()).collect();
        kept_open_folders(self.expanded.iter(), &roots)
    }

    // ---- Rendering -------------------------------------------------------

    /// The button that shows and hides the sidebar: the sidebar symbol
    /// Finder, Mail and Notes use, at the left end of the top bar (over the
    /// sidebar while it's shown, in the first document's tab bar while not).
    pub(super) fn render_sidebar_button(&self, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::Sizable as _;
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        Button::new("toggle-sidebar")
            .icon(gpui_kit::assets::IconName::PanelLeft)
            .small()
            .ghost()
            .tooltip(if self.settings.sidebar_visible { "Hide Sidebar (⌃⌘S)" } else { "Show Sidebar (⌃⌘S)" })
            .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(&ToggleSidebar, window, cx)))
            .into_any_element()
    }

    /// One group: its tab bar (with the document's view controls) and the
    /// document in front. A click anywhere in it gives it the focus.
    fn render_group(&self, g: usize, cx: &mut Context<Self>) -> AnyElement {
        let doc = self.groups[g].tabs[self.groups[g].active].clone();
        v_flex()
            .id(("group", g))
            .size_full()
            .capture_any_mouse_down(cx.listener(move |this, _, window, cx| this.focus_group(g, window, cx)))
            .child(self.render_tab_bar(g, cx))
            .child(div().flex_1().min_h_0().child(doc))
            .into_any_element()
    }

    /// Show or hide hidden files and folders (names starting with a dot) in
    /// the sidebar, as Finder's ⇧⌘. does. Every window follows.
    fn toggle_hidden_files(&mut self, _: &ToggleHiddenFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.update_settings(|s| s.show_hidden_files = !s.show_hidden_files, window, cx);
        self.rescan_all(cx);
    }

    /// Scan every sidebar folder again.
    pub(crate) fn rescan_all(&mut self, cx: &mut Context<Self>) {
        for ix in 0..self.folders.len() {
            self.rescan(ix, cx);
        }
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

/// Forward a document action to the document in front, for when the focus
/// isn't inside a document (the sidebar, say).
macro_rules! to_doc {
    ($action:ty, $method:ident) => {
        |this: &mut MainWindow, action: &$action, window: &mut Window, cx: &mut Context<MainWindow>| {
            let doc = this.doc().clone();
            doc.update(cx, |d, cx| d.$method(action, window, cx));
        }
    };
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let groups: AnyElement = if self.groups.len() == 1 {
            self.render_group(0, cx)
        } else {
            let mut split = gpui_kit::component::h_resizable("groups");
            for g in 0..self.groups.len() {
                split = split.child(gpui_kit::component::resizable_panel().child(self.render_group(g, cx)));
            }
            split.into_any_element()
        };

        let doc = self.doc().read(cx);
        let file_label = match &doc.file {
            Some(p) => links::display_safe(&p.display().to_string()),
            None => "Untitled".into(),
        };
        let dirty = doc.dirty;
        let vim_status = doc.vim_status();
        let editor_shown = !doc.is_blank() && (doc.plain_text || doc.settings.layout != Layout::Read);
        let position = editor_shown.then(|| doc.cursor_line_col(cx));
        let status = doc.status.clone().or_else(|| self.status.clone());
        let theme_note = self.palette.as_ref().filter(|p| p.original_text_contrast < 4.5).map(|p| {
            if p.text_brightened {
                format!("{}: dim text ({:.1}:1) brightened", p.name, p.original_text_contrast)
            } else {
                format!("{}: dim text ({:.1}:1)", p.name, p.original_text_contrast)
            }
        });

        v_flex()
            .id("main")
            .relative()
            .key_context("MscribeWindow")
            .track_focus(&self.focus_handle)
            // ⌘Z (Edit → Undo) right after Move to Trash puts it back, as in
            // Finder, before the editor's undo; any other key, and undo is
            // the editor's again.
            .capture_action(cx.listener(|this, _: &gpui_kit::component::input::Undo, _, cx| {
                if this.undo_trash(cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, _| {
                let m = &e.keystroke.modifiers;
                let undo = m.platform && !m.control && !m.alt && e.keystroke.key == "z";
                if !undo && !this.trashed.is_empty() && !matches!(e.keystroke.key.as_str(), "shift" | "cmd" | "control" | "alt" | "fn") {
                    this.trashed.clear();
                }
            }))
            .on_action(cx.listener(Self::add_folder))
            .on_action(cx.listener(Self::open_file))
            .on_action(cx.listener(Self::import_theme))
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_hidden_files))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::split_right))
            .on_action(cx.listener(Self::go_back))
            .on_action(cx.listener(Self::go_forward))
            .on_action(cx.listener(Self::focus_left_side))
            .on_action(cx.listener(Self::focus_right_side))
            // Document actions, when the focus is outside a document.
            .on_action(cx.listener(to_doc!(Save, save)))
            .on_action(cx.listener(to_doc!(find::Find, find)))
            .on_action(cx.listener(to_doc!(find::FindAndReplace, find_and_replace)))
            .on_action(cx.listener(to_doc!(find::FindNext, find_next)))
            .on_action(cx.listener(to_doc!(find::FindPrevious, find_previous)))
            .on_action(cx.listener(to_doc!(find::UseSelectionForFind, use_selection_for_find)))
            .on_action(cx.listener(to_doc!(review::CompareWithSaved, compare_with_saved)))
            .on_action(cx.listener(|this, _: &ShowEdit, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_layout(Layout::Edit, cx))
            }))
            .on_action(cx.listener(|this, _: &ShowSplit, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_layout(Layout::Split, cx))
            }))
            .on_action(cx.listener(|this, _: &ShowRead, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_layout(Layout::Read, cx))
            }))
            .on_action(cx.listener(|this, _: &WidthReadable, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_width(ReadingWidth::Readable, cx))
            }))
            .on_action(cx.listener(|this, _: &WidthWide, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_width(ReadingWidth::Wide, cx))
            }))
            .on_action(cx.listener(|this, _: &WidthFull, _, cx| {
                this.doc().clone().update(cx, |d, cx| d.set_width(ReadingWidth::Full, cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleVimHistory, window, cx| {
                let on = !this.settings.remember_vim_history;
                this.set_remember_vim_history(on, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSyncScrolling, window, cx| {
                let on = !this.settings.sync_scrolling;
                this.set_sync_scrolling(on, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVim, window, cx| {
                let on = !this.settings.vim_enabled;
                this.set_vim_enabled(on, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Bigger, window, cx| {
                let size = fonts::step_size(this.settings.text_size, true);
                this.set_text_size(size, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Smaller, window, cx| {
                let size = fonts::step_size(this.settings.text_size, false);
                this.set_text_size(size, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActualSize, window, cx| {
                let size = this.settings.base_text_size;
                this.set_text_size(size, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DuplicateDocument, window, cx| this.duplicate_document(window, cx)))
            .on_action(cx.listener(|this, _: &RenameDocument, window, cx| this.rename_document(window, cx)))
            .on_action(cx.listener(|this, _: &MoveDocument, window, cx| this.move_document(window, cx)))
            .on_action(cx.listener(|this, _: &ShowDocumentInFinder, _, cx| {
                if let Some(file) = this.doc().read(cx).file.clone() {
                    cx.reveal_path(&file);
                }
            }))
            // Close asks about unsaved changes in every tab first.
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
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    // Dragging the sidebar's edge: its width follows the
                    // pointer, and is kept when it's let go.
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<sidebar::SidebarResize>, window, cx| {
                        let left = f32::from(e.bounds.origin.x);
                        let window_width = f32::from(window.bounds().size.width);
                        let width = sidebar::sidebar_width(f32::from(e.event.position.x) - left, window_width);
                        if width != this.settings.sidebar_width {
                            this.settings.sidebar_width = width;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(|this, _: &sidebar::SidebarResize, _, cx| this.save_settings(cx)))
                    .when(self.settings.sidebar_visible, |d| d.child(self.render_sidebar(window, cx)))
                    .child(v_flex().flex_1().min_w_0().h_full().child(groups)),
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
                    .when(dirty, |d| d.child("Edited"))
                    // Where the cursor is, while the editor is on screen.
                    .children(position.map(|(line, col, _)| {
                        div().text_color(cx.theme().muted_foreground).child(format!("Ln {line}, Col {col}"))
                    }))
                    .child(div().flex_1())
                    .children(status.map(|s| {
                        // Red only for errors; information in the status bar's normal muted text.
                        let color = if s.error { cx.theme().danger } else { cx.theme().muted_foreground };
                        div().text_color(color).child(s.text)
                    }))
                    .children(theme_note),
            )
    }
}

/// Open a file in its default app, or a folder in Finder, by handing its
/// `file://` URL to macOS (NSWorkspace). Never by starting `/usr/bin/open`:
/// a sandboxed app shouldn't launch other programs. Callers decide first
/// whether it may be opened at all (links.rs); apps and other packages are
/// only ever revealed.
pub(crate) fn open_with_macos(path: &Path, cx: &mut App) {
    match links::file_url(path) {
        Some(url) => cx.open_url(&url),
        None => cx.reveal_path(path),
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
        // Shell start-up files. csh's and tcsh's own syntax has no grammar in
        // GPUI Kit; bash's colours their comments, strings and variables
        // correctly and the rest close enough.
        ".profile" | ".bashrc" | ".bash_profile" | ".bash_login" | ".bash_logout" | ".bash_aliases" | ".zshrc"
        | ".zshenv" | ".zprofile" | ".zlogin" | ".zlogout" | ".kshrc" | ".cshrc" | ".tcshrc" | ".login" | ".logout"
        | ".envrc" => return "bash",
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
        Some("sh" | "bash" | "zsh" | "ksh" | "csh" | "tcsh") => "bash",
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
        Some("asm" | "s") => "asm",
        _ => "text",
    }
}

/// The most sidebar folders remembered as open.
const MAX_OPEN_FOLDERS: usize = 2000;

/// The open folders worth keeping, as saved and as loaded: inside a sidebar
/// folder, by a plain path (no `..`, which `starts_with` would let out of
/// it), sorted, at most `MAX_OPEN_FOLDERS` (a damaged settings file can't
/// ask for more).
fn kept_open_folders<'a>(open: impl IntoIterator<Item = &'a PathBuf>, roots: &[PathBuf]) -> Vec<PathBuf> {
    use std::path::Component;
    let mut kept: Vec<PathBuf> = open
        .into_iter()
        .filter(|p| p.components().all(|c| matches!(c, Component::RootDir | Component::Normal(_))))
        .filter(|p| roots.iter().any(|r| p.starts_with(r)))
        .cloned()
        .collect();
    kept.sort();
    kept.dedup();
    kept.truncate(MAX_OPEN_FOLDERS);
    kept
}

/// The editor's colouring for a file: by its name, else (a script with no
/// telling name) by the program its `#!` line runs.
fn file_language(path: &Path, text: &str) -> &'static str {
    match editor_language(path) {
        "text" => shebang_language(text).unwrap_or("text"),
        language => language,
    }
}

/// The language of a script from its first line, `#!/bin/sh` or
/// `#!/usr/bin/env python3` say.
fn shebang_language(text: &str) -> Option<&'static str> {
    let line = text.lines().next()?.strip_prefix("#!")?;
    let mut words = line.split_whitespace();
    let mut program = words.next()?.rsplit('/').next()?;
    // `env` runs the next word that isn't an option or a setting.
    if program == "env" {
        program = words.find(|w| !w.starts_with('-') && !w.contains('='))?;
    }
    // python3.12 → python, perl5 → perl.
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    Some(match name {
        "sh" | "bash" | "zsh" | "ksh" | "dash" | "ash" | "csh" | "tcsh" => "bash",
        "python" | "pypy" => "python",
        "node" | "nodejs" | "deno" | "bun" => "javascript",
        "ruby" => "ruby",
        "php" => "php",
        "lua" | "luajit" => "lua",
        "make" | "gmake" => "make",
        _ => return None,
    })
}

/// Whether a change at `path`, under the sidebar folder `root`, can change
/// what the sidebar shows, so the folder is rescanned. Files with no
/// extension may be text (checked by the rescan), when the sidebar would
/// show them: in the folder itself or an open one. Hidden paths count only
/// while hidden files are shown, so git's own files (in .git, changing on
/// every git command) don't rescan.
fn sidebar_shows_change(path: &Path, root: &Path, show_hidden: bool, expanded: &HashSet<PathBuf>) -> bool {
    let hidden = path
        .strip_prefix(root)
        .is_ok_and(|rel| rel.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.')));
    if hidden && !show_hidden {
        return false;
    }
    let extensionless_shown =
        path.extension().is_none() && path.parent().is_some_and(|dir| dir == root || expanded.contains(dir));
    library::is_text_name(path) || extensionless_shown || path.is_dir() || !path.exists()
}

#[cfg(test)]
mod language_tests {
    // Explicit imports: `super::*` would bring in gpui_kit's `test` macro.
    use super::{MAX_OPEN_FOLDERS, editor_language, file_language, kept_open_folders, sidebar_shows_change};
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    /// Security review: remembered open folders are capped when loaded as
    /// well as saved, and none leaves its sidebar folder by `..`.
    #[test]
    fn remembered_open_folders_stay_inside_and_are_capped() {
        let roots = [PathBuf::from("/notes")];
        let open = [PathBuf::from("/notes/a"), PathBuf::from("/notes/../etc"), PathBuf::from("/elsewhere")];
        assert_eq!(kept_open_folders(&open, &roots), [PathBuf::from("/notes/a")]);
        let many: Vec<PathBuf> = (0..MAX_OPEN_FOLDERS + 10).map(|i| PathBuf::from(format!("/notes/{i}"))).collect();
        assert_eq!(kept_open_folders(&many, &roots).len(), MAX_OPEN_FOLDERS);
    }

    /// Security review: git's own files, and files with no extension in
    /// closed folders, don't rescan the sidebar.
    #[test]
    fn only_changes_the_sidebar_shows_rescan_it() {
        let root = std::env::temp_dir().join(format!("mscribe-rescan-{}", std::process::id()));
        let expanded: HashSet<PathBuf> = [root.join("open")].into_iter().collect();
        for rel in
            ["notes.md", "deploy", "open/deploy", "closed/deploy", ".git/index", ".git/ORIG_HEAD", ".git/notes.md"]
        {
            std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
            std::fs::write(root.join(rel), "x").unwrap();
        }
        let rescans =
            |rel: &str, show_hidden: bool| sidebar_shows_change(&root.join(rel), &root, show_hidden, &expanded);
        assert!(rescans("notes.md", false));
        assert!(rescans("deploy", false), "no extension, in the folder itself");
        assert!(rescans("open/deploy", false), "no extension, in an open folder");
        assert!(!rescans("closed/deploy", false), "no extension, in a closed folder");
        for git in [".git/index", ".git/ORIG_HEAD", ".git/index.lock", ".git/notes.md"] {
            assert!(!rescans(git, false), "{git}");
        }
        assert!(rescans(".git/notes.md", true), "hidden files shown");
        let _ = std::fs::remove_dir_all(&root);
    }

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
            ("boot.asm", "asm"),
            ("start.S", "asm"),
            (".zshrc", "bash"),
            (".bash_profile", "bash"),
            (".cshrc", "bash"),
            ("login.csh", "bash"),
            ("env.ksh", "bash"),
            (".gitignore", "text"),
            ("CMakeLists.txt", "cmake"),
            ("LICENSE", "text"),
            ("notes.txt", "text"),
        ] {
            assert_eq!(editor_language(Path::new(name)), lang, "{name}");
        }
    }

    #[test]
    fn scripts_get_their_language_from_the_first_line() {
        for (first_line, lang) in [
            ("#!/bin/sh", "bash"),
            ("#!/bin/bash -e", "bash"),
            ("#!/usr/bin/env python3", "python"),
            ("#!/usr/bin/env -S python3.12 -u", "python"),
            ("#!/usr/bin/env FOO=1 node", "javascript"),
            ("#! /usr/bin/ruby", "ruby"),
            ("#!/usr/bin/perl", "text"),
            ("# not a shebang", "text"),
            ("", "text"),
        ] {
            let text = format!("{first_line}\necho hi\n");
            assert_eq!(file_language(Path::new("deploy"), &text), lang, "{first_line:?}");
        }
        // A telling name wins over the first line.
        assert_eq!(file_language(Path::new("notes.md"), "#!/bin/sh\n"), "markdown");
    }
}
