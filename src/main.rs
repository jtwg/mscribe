//! mscribe: a Markdown reader and editor for macOS.

#![recursion_limit = "512"]
// mscribe's own code has no `unsafe`; the compiler keeps it that way.
#![forbid(unsafe_code)]

mod about_window;
mod access;
mod app;
mod assets;
mod diff;
mod disk;
#[cfg(test)]
mod editor_layout_tests;
mod files_search;
mod fonts;
mod fsutil;
mod help;
mod library;
mod links;
mod nvim;
mod search;
mod session;
mod settings;
mod settings_window;
mod syntax;
mod table_window;
mod terminal_theme;
mod theme_store;
mod tip_window;
mod tips;
mod trashing;
#[cfg(test)]
mod vendor_check;
mod vim;
mod watcher;

use gpui_kit::*;

/// The file named on the command line, if any: `mscribe notes.md`.
fn file_argument() -> Result<Option<std::path::PathBuf>, String> {
    let mut args = std::env::args_os().skip(1);
    let Some(arg) = args.next() else { return Ok(None) };
    if arg == "--help" || arg == "-h" {
        return Err("usage: mscribe [FILE.md]".into());
    }
    if arg == "--version" || arg == "-V" {
        return Err(format!("mscribe {}", env!("CARGO_PKG_VERSION")));
    }
    let path = std::path::PathBuf::from(&arg);
    if !path.is_file() {
        return Err(format!("mscribe: {} is not a file", path.display()));
    }
    Ok(Some(std::fs::canonicalize(&path).unwrap_or(path)))
}

/// Paths from `file://` URLs that macOS sends when files are opened in Finder.
fn paths_from_urls(urls: Vec<String>) -> Vec<std::path::PathBuf> {
    urls.iter().filter_map(|u| links::file_url_path(u)).collect()
}

/// Open files (and add folders) sent by Finder: double-click, Open With,
/// or dropping on the Dock icon. They go to the front document window, or a
/// new one if none is open.
fn open_from_finder(paths: Vec<std::path::PathBuf>, cx: &mut App) {
    let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
    let file = files.into_iter().find(|p| p.is_file());
    // With no window open, the file opens in a new one.
    let mut opened_here = false;
    if app::front_window(cx).is_none() {
        app::open_window(file.clone(), false, cx);
        if folders.is_empty() {
            return;
        }
        opened_here = true;
    }
    let Some((handle, view)) = app::front_window(cx) else { return };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                if !folders.is_empty() {
                    this.add_folder_paths(folders, cx);
                }
                // Otherwise, in a new tab of the front window.
                if let Some(file) = file.filter(|_| !opened_here) {
                    this.open_in_new_tab(file, window, cx);
                }
            })
            .ok();
        })
        .ok();
}

/// Bookmarked folders and files that were renamed or moved since last time:
/// point the sidebar's folders and the saved windows at their new places.
fn follow_moves(moved: Vec<(std::path::PathBuf, std::path::PathBuf)>) {
    if moved.is_empty() {
        return;
    }
    let follow = |p: &std::path::Path| {
        moved.iter().find_map(|(old, new)| {
            p.strip_prefix(old).ok().map(|rest| if rest.as_os_str().is_empty() { new.clone() } else { new.join(rest) })
        })
    };
    let mut settings = settings::Settings::load();
    let mut changed = false;
    for folder in &mut settings.folders {
        if let Some(new) = follow(folder) {
            *folder = new;
            changed = true;
        }
    }
    if changed {
        let _ = settings.save();
    }
    if let Some(mut session) = session::Session::load() {
        let mut changed = false;
        for tab in session.windows.iter_mut().flat_map(|w| w.groups.iter_mut()).flat_map(|g| g.tabs.iter_mut()) {
            if let Some(new) = follow(&tab.file) {
                tab.file = new;
                changed = true;
            }
        }
        if changed {
            let _ = session.save();
        }
    }
}

fn main() {
    let open = match file_argument() {
        Ok(open) => open,
        Err(message) => {
            println!("{message}");
            std::process::exit(if message.starts_with("mscribe:") { 1 } else { 0 });
        }
    };
    // GPUI Kit's icons (folders, checkmarks, dropdown arrows) are embedded
    // assets; without this source they draw as nothing.
    let app = gpui_kit::application().with_assets(assets::AppAssets);
    // Files opened from Finder arrive here, outside the app context, so
    // hand them to the app through a channel.
    let (finder_tx, mut finder_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();
    app.on_open_urls(move |urls| {
        let _ = finder_tx.unbounded_send(urls);
    });
    // Clicking the Dock icon with no window open opens one.
    app.on_reopen(|cx| {
        if app::front_window(cx).is_none() {
            app::open_window(None, true, cx);
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);

        cx.bind_keys(app::key_bindings());
        app::register_app_actions(cx);
        syntax::register_missing_highlights();
        // Settings works through the front document window.
        cx.on_action(|_: &app::ShowSettings, cx| {
            if app::front_window(cx).is_some() {
                settings_window::SettingsWindow::open(cx);
            }
        });

        // Menus are built by the main window, from its settings.

        // Tips that go through later (after a parent's approval, say).
        tips::finish_transactions();

        // First, access to the folders and files the user chose before (the
        // App Sandbox forgets it at quit); follow any that moved.
        let mut wanted: std::collections::BTreeSet<_> = settings::Settings::load().folders.into_iter().collect();
        if let Some(session) = session::Session::load() {
            wanted.extend(session.restorable(|_| true).files().cloned());
        }
        follow_moves(access::restore(&wanted, cx));
        // Every window and tab from last time, else one window with the last
        // file. A file named on the command line opens on top.
        if app::restore_session(cx) {
            if let Some(file) = open {
                open_from_finder(vec![file], cx);
            }
        } else {
            app::open_window(open, true, cx);
        }
        // Remember them all as mscribe quits, however it quits (⌘Q, the Dock,
        // logging out). This runs before the windows close.
        cx.on_app_quit(|cx| {
            app::save_session(cx);
            async {}
        })
        .detach();
        cx.spawn(async move |cx| {
            use futures::StreamExt as _;
            while let Some(urls) = finder_rx.next().await {
                let paths = paths_from_urls(urls);
                cx.update(|cx| open_from_finder(paths, cx));
            }
        })
        .detach();
        cx.activate(true);
    });
}
