//! Several document windows at once.
//!
//! Each window has its own document, and its own layout (Edit, Split,
//! Read), reading width and sidebar visibility; a new window starts with the
//! last ones used. Everything else in Settings, the sidebar's folders and
//! the imported themes are shared: a change in one window reaches the others.

use std::path::PathBuf;

use gpui_kit::*;

use super::{Folder, MainWindow};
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

fn register(handle: AnyWindowHandle, view: WeakEntity<MainWindow>, cx: &mut App) {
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
    let bounds = front(cx)
        .and_then(|(h, _)| h.update(cx, |_, window, _| window.bounds()).ok())
        .map(|b| Bounds::new(b.origin + point(px(24.), px(24.)), b.size))
        .unwrap_or_else(|| Bounds::centered(None, size(px(1400.), px(900.)), cx));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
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
    let next = all(cx).into_iter().find(|(_, v)| v.upgrade().is_some_and(|v| v.read(cx).any_dirty()));
    let Some((handle, view)) = next else {
        cx.quit();
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                this.confirm_discard_all(window, cx, Box::new(|_, _, cx| cx.defer(quit_all)));
            })
            .ok();
        })
        .ok();
}

impl MainWindow {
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
    fn receive_settings(&mut self, mut new: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.settings, Settings::default());
        new.layout = old.layout;
        new.width = old.width;
        new.sidebar_visible = old.sidebar_visible;
        new.last_file = old.last_file.clone();

        // Folders added or removed elsewhere.
        if new.folders != old.folders {
            let mut folders = Vec::with_capacity(new.folders.len());
            for path in &new.folders {
                match self.folders.iter().position(|f| &f.path == path) {
                    Some(i) => folders.push(self.folders.remove(i)),
                    None => {
                        self.expanded.insert(path.clone());
                        folders.push(Folder { path: path.clone(), tree: None, missing: false });
                    }
                }
            }
            self.folders = folders;
            self.settings = new.clone();
            for ix in 0..self.folders.len() {
                if self.folders[ix].tree.is_none() {
                    self.rescan(ix, cx);
                }
            }
            self.refresh_watches();
        }

        // History turned off elsewhere: forget it here too, in every tab.
        if old.remember_vim_history && !new.remember_vim_history {
            self.forget_vim_history();
        }
        let theme_changed = new.theme != old.theme || new.raise_contrast != old.raise_contrast;
        let vim_changed = new.vim_enabled != old.vim_enabled;
        self.settings = new;
        // Themes may have been imported or removed in the other window.
        self.themes = ThemeStore::load();
        if theme_changed {
            self.apply_theme(window, cx);
        }
        let (numbers, wrap) = (self.settings.show_line_numbers, self.settings.wrap_lines);
        self.editor.update(cx, |e, cx| {
            e.set_line_number(numbers, window, cx);
            e.set_soft_wrap(wrap, window, cx);
        });
        self.apply_text_settings(cx);
        if vim_changed {
            self.reset_vim(cx);
        }
        cx.notify();
    }
}
