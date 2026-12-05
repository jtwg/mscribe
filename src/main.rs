//! mscribe: a Markdown reader and editor for macOS.

#![recursion_limit = "512"]
// mscribe's own code has no `unsafe`; the compiler keeps it that way.
#![forbid(unsafe_code)]

mod app;
mod assets;
mod diff;
mod disk;
#[cfg(test)]
mod editor_layout_tests;
mod files_search;
mod fonts;
mod fsutil;
mod library;
mod links;
mod search;
mod settings;
mod settings_window;
mod syntax;
mod table_window;
mod terminal_theme;
mod theme_store;
#[cfg(test)]
mod vendor_check;
mod vim;
mod watcher;

use gpui_kit::*;

use app::MainWindow;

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

/// The main window, so files opened from Finder can be routed to it.
#[derive(Default)]
struct MainWindowHandle(Option<(AnyWindowHandle, WeakEntity<MainWindow>)>);
impl Global for MainWindowHandle {}

fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1400.), px(900.)), cx))),
        titlebar: Some(TitlebarOptions { title: Some("mscribe".into()), ..Default::default() }),
        ..Default::default()
    }
}

fn open_main_window(open: Option<std::path::PathBuf>, cx: &mut App) {
    let options = window_options(cx);
    match gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MainWindow::new(open, window, cx))) {
        Ok((handle, view)) => cx.set_global(MainWindowHandle(Some((handle, view.downgrade())))),
        Err(err) => eprintln!("mscribe: could not open a window: {err:#}"),
    }
}

/// Paths from `file://` URLs that macOS sends when files are opened in Finder.
fn paths_from_urls(urls: Vec<String>) -> Vec<std::path::PathBuf> {
    urls.iter().filter_map(|u| links::file_url_path(u)).collect()
}

/// Open files (and add folders) sent by Finder: double-click, Open With,
/// or dropping on the Dock icon.
fn open_from_finder(paths: Vec<std::path::PathBuf>, cx: &mut App) {
    let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|p| p.is_dir());
    let file = files.into_iter().find(|p| p.is_file());
    let existing = cx.try_global::<MainWindowHandle>().and_then(|h| h.0.clone()).filter(|(_, v)| v.upgrade().is_some());
    let Some((handle, view)) = existing else {
        open_main_window(file, cx);
        if !folders.is_empty()
            && let Some((handle, view)) = cx.try_global::<MainWindowHandle>().and_then(|h| h.0.clone())
        {
            handle.update(cx, |_, _, cx| view.update(cx, |this, cx| this.add_folder_paths(folders, cx)).ok()).ok();
        }
        return;
    };
    handle
        .update(cx, |_, window, cx| {
            window.activate_window();
            view.update(cx, |this, cx| {
                if !folders.is_empty() {
                    this.add_folder_paths(folders, cx);
                }
                if let Some(file) = file {
                    this.open_path(file, window, cx);
                }
            })
            .ok();
        })
        .ok();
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
        if cx.windows().is_empty() {
            open_main_window(None, cx);
        }
    });
    app.run(move |cx| {
        gpui_kit::init(cx);

        cx.bind_keys(app::key_bindings());
        app::register_app_actions(cx);
        syntax::register_missing_highlights();
        // Settings needs the main window, which holds the settings.
        cx.on_action(|_: &app::ShowSettings, cx| {
            if let Some(main) = cx.try_global::<MainWindowHandle>().and_then(|h| h.0.clone()) {
                settings_window::SettingsWindow::open(main, cx);
            }
        });

        // Menus are built by the main window, from its settings.

        open_main_window(open, cx);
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
