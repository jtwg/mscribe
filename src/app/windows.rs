//! Several document windows at once.
//!
//! Each window has its own document, and its own layout (Edit, Split,
//! Read), reading width and sidebar visibility; a new window starts with the
//! last ones used. Everything else in Settings, the sidebar's folders and
//! the imported themes are shared: a change in one window reaches the others.

use std::path::PathBuf;

use gpui_kit::*;

use super::{Folder, MainWindow};
use crate::session::{SavedBounds, SavedGroup, SavedTab, SavedWindow, Session, WindowState};
use crate::settings::Settings;
use crate::theme_store::ThemeStore;

actions!(mscribe, [NewWindow]);

/// The open document windows, most recently active first.
#[derive(Default)]
pub struct MainWindows(Vec<(AnyWindowHandle, WeakEntity<MainWindow>)>);
impl Global for MainWindows {}

/// Every open document window, most recently active first.
pub fn all(cx: &App) -> Vec<(AnyWindowHandle, WeakEntity<MainWindow>)> {
    cx.try_global::<MainWindows>()
        .map(|w| w.0.iter().filter(|(_, v)| v.upgrade().is_some()).cloned().collect())
        .unwrap_or_default()
}

/// The document window in front (or the last one used).
pub fn front(cx: &App) -> Option<(AnyWindowHandle, WeakEntity<MainWindow>)> {
    let windows = all(cx);
    let active = cx.active_window();
    windows.iter().find(|(h, _)| Some(*h) == active).cloned().or_else(|| windows.first().cloned())
}

pub(super) fn register(handle: AnyWindowHandle, view: WeakEntity<MainWindow>, cx: &mut App) {
    let mut windows = cx.try_global::<MainWindows>().map(|w| w.0.clone()).unwrap_or_default();
    windows.retain(|(h, v)| *h != handle && v.upgrade().is_some());
    windows.insert(0, (handle, view));
    cx.set_global(MainWindows(windows));
}

/// Open a document window: on `open`, else (at launch) the last file, else
/// empty. New windows are offset from the front one, as macOS cascades them.
/// Returns the new window.
pub fn open_window(
    open: Option<PathBuf>,
    restore_last: bool,
    cx: &mut App,
) -> Option<(AnyWindowHandle, WeakEntity<MainWindow>)> {
    open_window_at(open, restore_last, None, cx)
}

/// As `open_window`, at `placement` if given.
fn open_window_at(
    open: Option<PathBuf>,
    restore_last: bool,
    placement: Option<WindowBounds>,
    cx: &mut App,
) -> Option<(AnyWindowHandle, WeakEntity<MainWindow>)> {
    let mut cascaded = || {
        front(cx)
            .and_then(|(h, _)| h.update(cx, |_, window, _| window.bounds()).ok())
            .map(|b| Bounds::new(b.origin + point(px(24.), px(24.)), b.size))
            .unwrap_or_else(|| Bounds::centered(None, size(px(1400.), px(900.)), cx))
    };
    let window_bounds = match placement {
        Some(p) => p,
        None => WindowBounds::Windowed(cascaded()),
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions { title: Some("mscribe".into()), ..Default::default() }),
        ..Default::default()
    };
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MainWindow::new(open, restore_last, window, cx)))
    {
        Ok((handle, view)) => {
            register(handle, view.downgrade(), cx);
            Some((handle, view.downgrade()))
        }
        Err(err) => {
            eprintln!("mscribe: could not open a window: {err:#}");
            None
        }
    }
}

/// Quit, asking about unsaved changes window by window; Cancel stops.
pub fn quit_all(cx: &mut App) {
    forget_discard_choices(cx);
    ask_then(cx, |cx| cx.quit());
}

/// Every window's "Don't Save" answers from something cancelled are
/// forgotten, so they're asked about again.
fn forget_discard_choices(cx: &mut App) {
    for (_, view) in all(cx) {
        if let Some(view) = view.upgrade() {
            view.update(cx, |this, cx| this.forget_discard_choices(cx));
        }
    }
}

/// Ask about the unsaved changes not yet asked about, window by window,
/// then `done`; Cancel stops.
fn ask_then(cx: &mut App, done: fn(&mut App)) {
    let next = all(cx).into_iter().find(|(_, v)| v.upgrade().is_some_and(|v| v.read(cx).unasked(cx).is_some()));
    let Some((handle, view)) = next else {
        done(cx);
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.confirm_discard_rest(window, cx, Box::new(move |_, _, cx| cx.defer(move |cx| ask_then(cx, done))));
            })
            .ok();
        })
        .ok();
}

/// Settings › Reset mscribe…: every setting back to its default. After
/// asking about unsaved changes (Cancel stops), every window closes (tables
/// popped out, About and Leave a Tip too),
/// the settings, open windows, sidebar folders (and access to them) and Vim
/// history are forgotten, and one new window opens. Imported themes stay.
pub fn reset_all(cx: &mut App) {
    forget_discard_choices(cx);
    ask_then(cx, reset_now);
}

fn reset_now(cx: &mut App) {
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    cx.set_global(MainWindows::default());
    let mut failed = crate::settings::forget_saved_state();
    failed.extend(crate::access::forget_all(cx));
    let Some((handle, _)) = open_window(None, false, cx) else { return };
    // Anything left behind would come back next time: say so.
    if !failed.is_empty() {
        let detail = failed.join("\n");
        let _ = handle.update(cx, |_, window, cx| {
            let answer = window.prompt(
                PromptLevel::Warning,
                "mscribe couldn\u{2019}t reset everything",
                Some(&detail),
                &["OK"],
                cx,
            );
            cx.background_spawn(answer).detach();
        });
    }
}

/// Save every open window, front first (as mscribe quits).
pub fn save_session(cx: &mut App) {
    let mut windows = Vec::new();
    for (handle, view) in all(cx) {
        let Ok(bounds) = handle.update(cx, |_, window, _| window.window_bounds()) else { continue };
        if let Some(view) = view.upgrade() {
            windows.push(view.read(cx).saved(bounds, cx));
        }
    }
    // Bookmarks are kept only for what's needed next time: the sidebar
    // folders and the files that will reopen.
    // Within the limits on what's reopened, so no bookmark is kept for a
    // file that won't be.
    let session = Session { windows }.restorable(|_| true);
    let mut keep: Vec<PathBuf> = crate::settings::Settings::load().folders;
    keep.extend(session.files().cloned());
    if let Err(err) = session.save() {
        eprintln!("mscribe: couldn't save the open windows: {err}");
    }
    crate::access::keep_only(&keep, cx);
}

/// Reopen the windows open when mscribe last quit. Returns whether any were.
pub fn restore_session(cx: &mut App) -> bool {
    let Some(session) = Session::load() else { return false };
    // Files are checked as their tabs open, in the background, never here:
    // one on an unreachable server could hang the launch.
    let session = session.restorable(|_| true);
    if session.windows.is_empty() {
        return false;
    }
    let screens: Vec<(f32, f32, f32, f32)> = cx
        .displays()
        .iter()
        .map(|d| {
            let b = d.bounds();
            (f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
        })
        .collect();
    // Back to front, so the front window ends up in front.
    for saved in session.windows.iter().rev() {
        let placement = saved.bounds.on_screen(&screens).map(|b| {
            let bounds = Bounds::new(point(px(b.x), px(b.y)), size(px(b.width), px(b.height)));
            match saved.state {
                WindowState::Windowed => WindowBounds::Windowed(bounds),
                WindowState::Maximized => WindowBounds::Maximized(bounds),
                WindowState::FullScreen => WindowBounds::Fullscreen(bounds),
            }
        });
        let Some((handle, view)) = open_window_at(None, false, placement, cx) else { continue };
        let saved = saved.clone();
        let _ = handle.update(cx, |_, window, cx| view.update(cx, |this, cx| this.restore(&saved, window, cx)));
    }
    true
}

impl MainWindow {
    /// This window, for the session file.
    pub(super) fn saved(&self, bounds: WindowBounds, cx: &App) -> SavedWindow {
        let (state, b) = match bounds {
            WindowBounds::Windowed(b) => (WindowState::Windowed, b),
            WindowBounds::Maximized(b) => (WindowState::Maximized, b),
            WindowBounds::Fullscreen(b) => (WindowState::FullScreen, b),
        };
        let mut focused_group = self.focused_group;
        let mut groups = Vec::new();
        for (g, group) in self.groups.iter().enumerate() {
            let mut tabs = Vec::new();
            let mut active = 0;
            for (t, doc) in group.tabs.iter().enumerate() {
                let d = doc.read(cx);
                // Untitled documents aren't kept.
                let Some(file) = d.file.clone() else { continue };
                if t == group.active {
                    active = tabs.len();
                }
                tabs.push(SavedTab { file, layout: d.settings.layout, width: d.settings.width });
            }
            if tabs.is_empty() {
                if g < self.focused_group {
                    focused_group -= 1;
                }
                continue;
            }
            groups.push(SavedGroup { active, tabs });
        }
        SavedWindow {
            bounds: SavedBounds {
                x: f32::from(b.origin.x),
                y: f32::from(b.origin.y),
                width: f32::from(b.size.width),
                height: f32::from(b.size.height),
            },
            state,
            sidebar_visible: self.settings.sidebar_visible,
            sidebar_width: Some(self.settings.sidebar_width),
            focused_group: focused_group.min(groups.len().saturating_sub(1)),
            groups,
        }
    }

    /// Fill this (new) window from the session file: its groups and tabs,
    /// each document's view, and the sidebar.
    pub(super) fn restore(&mut self, saved: &SavedWindow, window: &mut Window, cx: &mut Context<Self>) {
        let mut groups = Vec::new();
        for group in &saved.groups {
            let mut tabs = Vec::new();
            for tab in &group.tabs {
                let doc = self.new_doc(window, cx);
                let (file, layout, width) = (tab.file.clone(), tab.layout, tab.width);
                doc.update(cx, |d, cx| {
                    d.settings.layout = layout;
                    d.settings.width = width;
                    d.open_in_background(file, window, cx);
                });
                tabs.push(doc);
            }
            if !tabs.is_empty() {
                let active = group.active.min(tabs.len() - 1);
                groups.push(super::tabs::Group { tabs, active });
            }
        }
        if groups.is_empty() {
            return;
        }
        // The empty document the window started with goes.
        for doc in self.all_docs().map(|d| d.entity_id()).collect::<Vec<_>>() {
            self.doc_subscriptions.remove(&doc);
        }
        self.groups = groups;
        self.focused_group = saved.focused_group.min(self.groups.len() - 1);
        self.settings.sidebar_visible = saved.sidebar_visible;
        self.settings.sidebar_width = saved.sidebar_width.unwrap_or(super::sidebar::SIDEBAR_WIDTH);
        let front = self.doc().clone();
        front.update(cx, |d, cx| d.focus(window, cx));
        self.settings.last_file = front.read(cx).file.clone();
        self.update_title(window, cx);
        self.refresh_watches(cx);
        self.refresh_menus(cx);
        cx.notify();
    }

    /// This window came to the front: it's the one Finder and Settings use,
    /// and the menus show its layout.
    pub(super) fn became_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() {
            register(window.window_handle(), cx.entity().downgrade(), cx);
            self.refresh_menus(cx);
        }
    }

    /// Send this window's settings to the other windows.
    pub(super) fn broadcast_settings(&self, cx: &mut Context<Self>) {
        let me = cx.entity().entity_id();
        let settings = self.settings.clone();
        cx.defer(move |cx| {
            for (handle, view) in all(cx) {
                if view.entity_id() == me {
                    continue;
                }
                let settings = settings.clone();
                handle
                    .update(cx, |_, window, cx| {
                        view.update(cx, |this, cx| this.receive_settings(settings, window, cx)).ok();
                    })
                    .ok();
            }
        });
    }

    /// Settings changed in another window: take everything but this
    /// window's own view of its document, and apply it (without sending it
    /// on again).
    pub(super) fn receive_settings(&mut self, mut new: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.settings, Settings::default());
        new.layout = old.layout;
        new.width = old.width;
        new.sidebar_visible = old.sidebar_visible;
        // Each window's sidebar is as wide as it was dragged there.
        new.sidebar_width = old.sidebar_width;
        new.last_file = old.last_file.clone();

        // Folders added or removed elsewhere.
        if new.folders != old.folders {
            let mut folders = Vec::with_capacity(new.folders.len());
            for path in &new.folders {
                match self.folders.iter().position(|f| &f.path == path) {
                    Some(i) => folders.push(self.folders.remove(i)),
                    None => {
                        self.expanded.insert(path.clone());
                        folders.push(Folder::new(path.clone()));
                    }
                }
            }
            // What's left was removed in the other window: stop its scans, and
            // a Find in Files walk here, which may be going through it.
            for removed in &self.folders {
                removed.stop_scan();
            }
            if !self.folders.is_empty() {
                self.stop_files_search();
            }
            self.folders = folders;
            self.forget_unlisted_file();
            self.settings = new.clone();
            for ix in 0..self.folders.len() {
                if self.folders[ix].tree.is_none() {
                    self.rescan(ix, cx);
                }
            }
            self.refresh_watches(cx);
        }

        let hidden_changed = new.show_hidden_files != old.show_hidden_files;
        let theme_changed = new.theme != old.theme || new.raise_contrast != old.raise_contrast;
        self.settings = new;
        // Themes may have been imported or removed in the other window.
        self.themes = ThemeStore::load();
        if theme_changed {
            self.apply_theme(window, cx);
        }
        self.apply_text_settings(cx);
        // Every document takes the shared settings (Vim, history, editor
        // options, folders), keeping its own view.
        self.share(window, cx);
        if hidden_changed {
            self.rescan_all(cx);
        }
        cx.notify();
    }
}
